use super::{
    catalog::Catalog,
    clause::Clause,
    place::path_before,
    query::{Declared, Reader},
    scan::Kind,
    statement::Statement,
};
use crate::complete::{Named, Subject};

#[derive(Clone, Copy)]
pub struct NameRequest<'a> {
    pub text: &'a str,
    /// In bytes, somewhere in the name.
    pub offset: usize,
    pub catalog: &'a Catalog,
}

/// What a name in the text stands for.
///
/// Can take a few milliseconds. Never call it on the UI thread.
pub fn named_at(request: NameRequest<'_>) -> Option<Named> {
    let NameRequest {
        text,
        offset,
        catalog,
    } = request;
    let statement = Statement::at(text, offset)?;
    let holds = |position: &usize| {
        let token = statement.token(*position);
        token.is_some_and(|token| (token.range.start..=token.range.end).contains(&offset))
    };
    let position = (0..statement.len())
        .filter(holds)
        .find(|position| statement.name(*position).is_some())?;
    let reader = Reader {
        statement: &statement,
        catalog,
    };
    Some(Named {
        range: statement.token(position)?.range.clone(),
        subject: subject(&reader, position)?,
    })
}

fn subject(reader: &Reader<'_>, position: usize) -> Option<Subject> {
    let Reader { statement, catalog } = reader;
    let name = statement.name(position)?;
    let (path, start) = path_before(statement, position);
    let whole = [path.as_slice(), std::slice::from_ref(&name)].concat();
    let scope = reader.scope(start);
    let is_in_front = statement.is(position + 1, Kind::Dot);
    if scope.clause == Clause::Table && scope.group.is_none() {
        let is_with = path.is_empty() && scope.with.iter().any(|with| with.name == name);
        let table = catalog.find(&whole).filter(|_| !is_with && !is_in_front)?;
        return Some(Subject::Table(table.object.object.clone()));
    }
    let column = scope.column(&path, &name).filter(|_| !is_in_front);
    if let Some(column) = column {
        return column.from.map(Declared::subject);
    }
    if statement.is(position + 1, Kind::Open)
        && let Some(function) = catalog.function(&whole.join("."))
    {
        return Some(Subject::Function(function.name.clone()));
    }
    let source = scope.source(&name).filter(|_| path.is_empty())?;
    Some(Subject::Table(source.table?.object.object.clone()))
}
