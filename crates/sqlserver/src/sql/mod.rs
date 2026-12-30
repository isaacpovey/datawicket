//! Reads T-SQL as far as labels need. There is no parser of SQL Server's own to build on.

mod lexer;
mod name;
mod split;

pub(crate) use lexer::{Kind, Token, tokens};
pub(crate) use name::{Name, NameReader, quoted, quoted_if_needed, text_literal};
pub(crate) use split::{Statement, end_of_statement, places, statements};
