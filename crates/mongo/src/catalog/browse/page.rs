use std::ops::ControlFlow;

use datawicket_core::{
    browse::{BrowseRequest, Page, PageContent},
    engine::Gate,
    operation::Operation,
    value::Value,
};
use mongodb::bson::{Document, RawDocument, RawDocumentBuf, doc};

use super::{
    filter,
    label::risk,
    order::{ID, Order, sort_path},
};
use crate::{
    catalog::{
        Catalog,
        error::CatalogError,
        namespace::Namespace,
        read::{Command, Reader},
    },
    value::{to_shell_text, to_value},
};

/// Room for the largest document. Decoded, small values take several times as much.
const MAX_BYTES: usize = 16 * 1024 * 1024;

pub(crate) struct Browsing<'a> {
    pub request: &'a BrowseRequest,
    pub gate: &'a dyn Gate,
}

/// Documents as the server sent them.
struct Answers {
    kept: Vec<RawDocumentBuf>,
    has_more: bool,
}

impl Catalog {
    pub(crate) async fn page(
        &self,
        reader: Reader<'_>,
        Browsing { request, gate }: Browsing<'_>,
    ) -> Result<Page, CatalogError> {
        let namespace = Namespace::of(&request.object)?;
        let filter = filter(request)?;
        let order = Order::of(request.sort.as_ref(), namespace.kind(reader).await?)?;
        let start = order.start(request.after.as_ref())?;
        gate.admit(&self.operation(request, &filter)?).await?;

        // One more says whether there is another page
        let rows = i64::from(request.limit.get()) + 1;
        let stages = order.stages(start);
        let pipeline: Vec<_> = [doc! { "$match": filter }]
            .into_iter()
            .chain(stages)
            .chain([doc! { "$limit": rows }])
            .collect();
        let document = doc! {
            "aggregate": &namespace.collection,
            "pipeline": pipeline,
            "cursor": { "batchSize": rows },
        };
        let command = Command {
            database: &namespace.database,
            document,
        };
        let mut answers = Answers {
            kept: vec![],
            has_more: false,
        };
        let limit = usize::try_from(request.limit.get()).unwrap_or(usize::MAX);
        reader
            .each(command, |answer| answers.take(answer, limit))
            .await?;
        answers.page(&order)
    }

    fn operation(
        &self,
        request: &BrowseRequest,
        filter: &Document,
    ) -> Result<Operation, CatalogError> {
        let (risk, traits) = risk(filter);
        Ok(Operation {
            summary: format!("find {}", Namespace::of(&request.object)?.collection),
            source: self.browse_source(request)?,
            risk,
            objects: vec![request.object.clone()],
            traits,
        })
    }

    /// The first page.
    pub(crate) fn browse_source(&self, request: &BrowseRequest) -> Result<String, CatalogError> {
        let collection = Namespace::of(&request.object)?.in_shell(&self.default_database);
        let filter = shell_text(&filter(request)?)?;
        let sort = match &request.sort {
            Some(sort) => {
                let sign = if sort.descending { -1 } else { 1 };
                let mut fields = doc! { sort_path(sort)?: sign };
                fields.insert(ID, sign);
                format!(".sort({})", shell_text(&fields)?)
            }
            None => String::new(),
        };
        let limit = request.limit;
        Ok(format!("{collection}.find({filter}){sort}.limit({limit})"))
    }
}

fn filter(request: &BrowseRequest) -> Result<Document, CatalogError> {
    let filter = request.filter.as_deref().map(filter::parse).transpose()?;
    Ok(filter.unwrap_or_default())
}

fn shell_text(document: &Document) -> Result<String, CatalogError> {
    let raw = RawDocumentBuf::try_from(document).or(Err(CatalogError::Malformed))?;
    Ok(to_shell_text(&to_value((&*raw).into())?)?)
}

impl Answers {
    fn take(&mut self, answer: &RawDocument, limit: usize) -> ControlFlow<()> {
        let kept: usize = self.kept.iter().map(|kept| kept.as_bytes().len()).sum();
        let fits = self.kept.is_empty() || kept + answer.as_bytes().len() <= MAX_BYTES;
        if self.kept.len() == limit || !fits {
            self.has_more = true;
            return ControlFlow::Break(());
        }
        self.kept.push(answer.to_owned());
        ControlFlow::Continue(())
    }

    fn page(self, order: &Order) -> Result<Page, CatalogError> {
        let next = match self.kept.last() {
            Some(last) if self.has_more => Some(order.key(last)?),
            Some(_) | None => None,
        };
        let documents = self
            .kept
            .iter()
            .map(|answer| Ok(readable(order.document(answer)?)))
            .collect::<Result<_, CatalogError>>()?;
        Ok(Page {
            content: PageContent::Documents(documents),
            next,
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
