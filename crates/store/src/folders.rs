use std::iter::once;

use datawicket_core::connection::{ConnectionId, Folder, FolderId};
use rusqlite::{OptionalExtension, params};

use crate::{
    Area, Connections, StoreError,
    column::Text,
    store::{Scope, found},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Item {
    Folder(FolderId),
    Connection(ConnectionId),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MoveItem {
    pub item: Item,
    /// `None` is the top level.
    pub folder: Option<FolderId>,
    /// Index among everything else in that folder. Past the end means last.
    pub position: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenameFolder {
    pub id: FolderId,
    pub name: String,
}

impl Connections {
    pub async fn create_folder(&self, folder: Folder) -> Result<(), StoreError> {
        self.store
            .write(&[Area::Connections], move |scope| {
                scope.sql.execute(
                    "insert into folders (id, name, position) values (?1, ?2, ?3)",
                    params![Text(folder.id), folder.name, folder.position],
                )?;
                place(
                    scope,
                    MoveItem {
                        item: Item::Folder(folder.id),
                        folder: folder.parent,
                        position: folder.position,
                    },
                )
            })
            .await
    }

    pub async fn rename_folder(&self, rename: RenameFolder) -> Result<(), StoreError> {
        self.store
            .write(&[Area::Connections], move |scope| {
                let renamed = scope.sql.execute(
                    "update folders set name = ?2 where id = ?1",
                    params![Text(rename.id), rename.name],
                )?;
                found(renamed)
            })
            .await
    }

    pub async fn move_to(&self, to: MoveItem) -> Result<(), StoreError> {
        self.store
            .write(&[Area::Connections], move |scope| place(scope, to))
            .await
    }

    /// The folder's contents take its place in its parent.
    pub async fn delete_folder(&self, id: FolderId) -> Result<(), StoreError> {
        self.store
            .write(&[Area::Connections], move |scope| delete_folder(scope, id))
            .await
    }
}

pub(crate) fn load_folders(scope: &Scope<'_>) -> Result<Vec<Folder>, StoreError> {
    let mut statement = scope
        .sql
        .prepare("select id, parent_id, name, position from folders order by position")?;
    let folders = statement
        .query_map([], |row| {
            Ok(Folder {
                id: row.get::<_, Text<_>>(0)?.0,
                parent: row.get::<_, Option<Text<_>>>(1)?.map(|Text(id)| id),
                name: row.get(2)?,
                position: row.get(3)?,
            })
        })?
        .collect::<Result<_, _>>()?;
    Ok(folders)
}

pub(crate) fn place(scope: &Scope<'_>, to: MoveItem) -> Result<(), StoreError> {
    if puts_folder_in_itself(scope, to)? {
        return Err(StoreError::FolderLoop);
    }
    let items = with_item_placed(contents(scope, to.folder)?, to);
    write_contents(scope, to.folder, items)
}

fn delete_folder(scope: &Scope<'_>, id: FolderId) -> Result<(), StoreError> {
    let parent = scope
        .sql
        .query_row(
            "select parent_id from folders where id = ?1",
            [Text(id)],
            |row| row.get::<_, Option<Text<_>>>(0),
        )
        .optional()?
        .ok_or(StoreError::NotFound)?
        .map(|Text(id)| id);
    let inside = contents(scope, Some(id))?;
    let items = contents(scope, parent)?
        .into_iter()
        .flat_map(|item| match item {
            Item::Folder(folder) if folder == id => inside.clone(),
            Item::Folder(_) | Item::Connection(_) => vec![item],
        })
        .collect();
    write_contents(scope, parent, items)?;
    scope
        .sql
        .execute("delete from folders where id = ?1", [Text(id)])?;
    Ok(())
}

fn puts_folder_in_itself(scope: &Scope<'_>, to: MoveItem) -> Result<bool, StoreError> {
    let (Item::Folder(moving), Some(target)) = (to.item, to.folder) else {
        return Ok(false);
    };
    let inside = scope.sql.query_row(
        "with recursive above (id) as (
             select ?1 union
             select parent_id from folders join above on folders.id = above.id
         )
         select exists (select 1 from above where id = ?2)",
        [Text(target), Text(moving)],
        |row| row.get(0),
    )?;
    Ok(inside)
}

fn contents(scope: &Scope<'_>, folder: Option<FolderId>) -> Result<Vec<Item>, StoreError> {
    let mut statement = scope.sql.prepare(
        "select id, true as is_folder, position from folders where parent_id is ?1
         union all
         select id, false, position from connections where folder_id is ?1
         order by position",
    )?;
    let items = statement
        .query_map([folder.map(Text)], |row| match row.get(1)? {
            true => Ok(Item::Folder(row.get::<_, Text<_>>(0)?.0)),
            false => Ok(Item::Connection(row.get::<_, Text<_>>(0)?.0)),
        })?
        .collect::<Result<_, _>>()?;
    Ok(items)
}

fn with_item_placed(items: Vec<Item>, to: MoveItem) -> Vec<Item> {
    let others = items.into_iter().filter(|item| *item != to.item);
    let (before, after): (Vec<_>, Vec<_>) = (0..)
        .zip(others)
        .partition(|(index, _)| *index < to.position);
    before
        .into_iter()
        .chain(once((to.position, to.item)))
        .chain(after)
        .map(|(_, item)| item)
        .collect()
}

fn write_contents(
    scope: &Scope<'_>,
    folder: Option<FolderId>,
    items: Vec<Item>,
) -> Result<(), StoreError> {
    let mut place_folder = scope
        .sql
        .prepare("update folders set parent_id = ?2, position = ?3 where id = ?1")?;
    let mut place_connection = scope
        .sql
        .prepare("update connections set folder_id = ?2, position = ?3 where id = ?1")?;
    for (position, item) in (0_i64..).zip(items) {
        let folder = folder.map(Text);
        let placed = match item {
            Item::Folder(id) => place_folder.execute(params![Text(id), folder, position])?,
            Item::Connection(id) => {
                place_connection.execute(params![Text(id), folder, position])?
            }
        };
        found(placed)?;
    }
    Ok(())
}
