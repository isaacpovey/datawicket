use std::ops::ControlFlow;

use datawicket_core::{
    browse::{BrowseRequest, Page, PageContent},
    catalog::ObjectKind,
    engine::Gate,
    operation::{Operation, Trait},
    value::Value,
};
use mongodb::bson::{Document, RawDocument, RawDocumentBuf, doc};

use super::{
    filter,
    order::{Last, Order, order_at_first},
};
use crate::{
    catalog::{
        Catalog,
        error::CatalogError,
        namespace::{CollectionKind, Namespace},
        read::{Command, Reader},
        view::{JavaScript, javascript},
    },
    script::{Label, filter_label},
    value::{plain_name, to_shell_text, to_value},
};

/// Room for the largest document. Decoded, small values take several times as much.
const MAX_BYTES: usize = 16 * 1024 * 1024;

pub(crate) struct Browsing<'a> {
    pub request: &'a BrowseRequest,
    pub gate: &'a dyn Gate,
}

/// What is read, before anything is sent.
struct Reading<'a> {
    request: &'a BrowseRequest,
    filter: Document,
    order: Order,
}

struct Answers {
    limit: usize,
    kept: Vec<RawDocumentBuf>,
    /// Of what is kept.
    bytes: usize,
    has_more: bool,
    keys: Keys,
}

/// The keys that come between the documents. Only the last one is of use.
#[derive(Default)]
struct Keys {
    are_sent: bool,
    is_next: bool,
    last: Option<RawDocumentBuf>,
}

impl Catalog {
    pub(crate) async fn page(
        &self,
        reader: Reader<'_>,
        Browsing { request, gate }: Browsing<'_>,
    ) -> Result<Page, CatalogError> {
        let namespace = Namespace::of(&request.object)?;
        let kind = namespace.kind(reader).await?;
        let reading = Reading::of(request, kind)?;
        let start = reading.order.start(request.after.as_ref())?;
        let operation = self.operation(&reading, javascript(reader, &namespace, kind).await?)?;
        gate.admit(&operation).await?;

        let Reading { filter, order, .. } = reading;
        // One more says whether there is another page
        let rows = i64::from(request.limit.get()) + 1;
        let pipeline: Vec<_> = [doc! { "$match": filter }]
            .into_iter()
            .chain(order.stages(start, rows))
            .collect();
        let document = doc! {
            "aggregate": &namespace.collection,
            "pipeline": pipeline,
            "cursor": { "batchSize": if order.sends_keys() { 2 * rows } else { rows } },
        };
        let command = Command {
            database: &namespace.database,
            document,
        };
        let limit = usize::try_from(request.limit.get()).unwrap_or(usize::MAX);
        let mut answers = Answers::up_to(limit, &order);
        reader.each(command, |answer| answers.take(answer)).await?;
        Ok(Page {
            order_at_first: order_at_first(kind),
            ..answers.page(&order)?
        })
    }

    fn operation(
        &self,
        reading: &Reading<'_>,
        in_view: JavaScript,
    ) -> Result<Operation, CatalogError> {
        let object = &reading.request.object;
        let Label { risk, traits, .. } = reading_label(&reading.filter, in_view)?;
        Ok(Operation {
            summary: format!("find {}", plain_name(&Namespace::of(object)?.collection)),
            source: self.source(reading)?,
            risk,
            objects: vec![object.clone()],
            traits,
        })
    }

    /// The first page. Without a sort it has no order, because only the server knows whether the
    /// collection is a time series.
    pub(crate) fn browse_source(&self, request: &BrowseRequest) -> Result<String, CatalogError> {
        let kind = match request.object.kind {
            ObjectKind::View => CollectionKind::View,
            ObjectKind::Database
            | ObjectKind::Schema
            | ObjectKind::Table
            | ObjectKind::MaterializedView
            | ObjectKind::Function
            | ObjectKind::Type
            | ObjectKind::Collection => CollectionKind::Collection,
        };
        let mut reading = Reading::of(request, kind)?;
        if request.sort.is_none() {
            reading.order = Order::AsItIs;
        }
        self.source(&reading)
    }

    fn source(&self, reading: &Reading<'_>) -> Result<String, CatalogError> {
        let object = Namespace::of(&reading.request.object)?;
        let collection = object.in_shell(&self.default_database);
        let filter = shell_text(&reading.filter)?;
        let sort = match reading.order.sort() {
            Some(sort) => format!(".sort({})", shell_text(&sort)?),
            None => String::new(),
        };
        let limit = reading.request.limit;
        Ok(format!("{collection}.find({filter}){sort}.limit({limit})"))
    }
}

impl<'a> Reading<'a> {
    fn of(request: &'a BrowseRequest, kind: CollectionKind) -> Result<Self, CatalogError> {
        Ok(Self {
            request,
            filter: filter(request)?,
            order: Order::of(request.sort.as_ref(), kind)?,
        })
    }
}

pub(super) fn reading_label(filter: &Document, in_view: JavaScript) -> Result<Label, CatalogError> {
    let label = filter_label(filter).and(Label::of_reading(in_view));
    // Often a typing mistake, which a refusal would not explain
    match label.traits.contains(&Trait::NotUnderstood) {
        true => Err(CatalogError::UnknownOperator),
        false => Ok(label),
    }
}

fn filter(request: &BrowseRequest) -> Result<Document, CatalogError> {
    let filter = request.filter.as_deref().map(filter::parse).transpose()?;
    Ok(filter.unwrap_or_default())
}

pub(super) fn shell_text(document: &Document) -> Result<String, CatalogError> {
    let raw = RawDocumentBuf::try_from(document).or(Err(CatalogError::Malformed))?;
    Ok(to_shell_text(&to_value((&*raw).into())?)?)
}

impl Answers {
    fn up_to(limit: usize, order: &Order) -> Self {
        Self {
            limit,
            kept: vec![],
            bytes: 0,
            has_more: false,
            keys: Keys {
                are_sent: order.sends_keys(),
                ..Keys::default()
            },
        }
    }

    fn take(&mut self, answer: &RawDocument) -> ControlFlow<()> {
        if self.keys.is_next {
            self.keys.last = Some(answer.to_owned());
            self.keys.is_next = false;
            return ControlFlow::Continue(());
        }
        let bytes = self.bytes + answer.as_bytes().len();
        let fits = self.kept.is_empty() || bytes <= MAX_BYTES;
        if self.kept.len() == self.limit || !fits {
            self.has_more = true;
            return ControlFlow::Break(());
        }
        self.bytes = bytes;
        self.kept.push(answer.to_owned());
        self.keys.is_next = self.keys.are_sent;
        ControlFlow::Continue(())
    }

    fn page(self, order: &Order) -> Result<Page, CatalogError> {
        if self.keys.is_next {
            return Err(CatalogError::Malformed);
        }
        let next = match self.kept.last() {
            Some(document) if self.has_more => {
                let key = self.keys.last.as_deref();
                Some(order.key(Last { document, key })?)
            }
            Some(_) | None => None,
        };
        let documents = self.kept.iter().map(|document| readable(document));
        Ok(Page {
            content: PageContent::Documents(documents.collect()),
            next,
            order_at_first: None,
        })
    }
}

/// One broken document must not hide the others. Nothing takes this value back.
fn readable(document: &RawDocument) -> Value {
    to_value(document.into()).unwrap_or_else(|error| Value::Tagged {
        type_name: "unreadable".to_owned(),
        text: error.to_string(),
    })
}

#[cfg(test)]
mod tests {
    use std::{num::NonZeroU32, time::Instant};

    use datawicket_core::{browse::Sort, catalog::ObjectRef};
    use mongodb::bson::rawdoc;

    use super::*;

    fn request(kind: ObjectKind, sort: Option<(&str, bool)>) -> BrowseRequest {
        BrowseRequest {
            object: ObjectRef {
                kind,
                path: vec!["activity".to_owned(), "carts".to_owned()],
            },
            filter: None,
            sort: sort.map(|(name, descending)| Sort {
                path: vec![name.to_owned()],
                descending,
            }),
            after: None,
            limit: NonZeroU32::new(5).unwrap(),
        }
    }

    #[test]
    fn the_script_of_a_page_has_its_order() {
        use ObjectKind::{Collection, View};
        for (kind, sort, expected) in [
            (Collection, None, ""),
            (Collection, Some(("_id", true)), ".sort({ _id: -1 })"),
            (Collection, Some(("_id", false)), ".sort({ _id: 1 })"),
            (Collection, Some(("a", true)), ".sort({ a: -1, _id: -1 })"),
            (View, None, ""),
            (View, Some(("_id", true)), ".sort({ _id: -1 })"),
            (View, Some(("a", false)), ".sort({ a: 1 })"),
        ] {
            let source = Catalog::of("activity".to_owned()).browse_source(&request(kind, sort));
            let expected = format!("db.getCollection(\"carts\").find({{}}){expected}.limit(5)");
            assert_eq!(source.ok(), Some(expected));
        }
    }

    #[test]
    fn a_document_without_its_key_is_refused() {
        let request = request(ObjectKind::Collection, Some(("a", false)));
        let order = Order::of(request.sort.as_ref(), CollectionKind::Collection).unwrap();
        let document = rawdoc! { "_id": 1, "a": 2 };
        let key = rawdoc! { "value": 2, "id": 1 };
        for (sent, is_whole) in [
            (&[&document, &key][..], true),
            (&[&document], false),
            (&[&document, &key, &document], false),
        ] {
            let mut answers = Answers::up_to(5, &order);
            for answer in sent {
                assert!(answers.take(answer).is_continue());
            }
            let page = answers.page(&order);
            assert_eq!(page.is_ok(), is_whole, "{page:?}");
        }
    }

    #[test]
    fn many_small_documents_take_little_time() {
        let mut answers = Answers::up_to(usize::MAX, &Order::AsItIs);
        let started = Instant::now();
        for number in 0..60_000 {
            let answer = rawdoc! { "_id": number };
            assert!(answers.take(&answer).is_continue());
        }
        assert!(started.elapsed().as_secs() < 3, "{:?}", started.elapsed());
    }
}
