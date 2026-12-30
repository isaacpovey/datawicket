use gpui::{App, Context, Pixels, Point, point, px};

pub use super::link::Status;
use super::{Row, Sidebar, row_view::ROW_HEIGHT, rows::tests::line};
use crate::services::SignInToAws;

impl Sidebar {
    /// Every row as text, with a star at the selected one.
    pub fn listed(&self, cx: &App) -> Vec<String> {
        let selected = self.position();
        self.rows
            .iter()
            .enumerate()
            .map(|(position, row)| {
                let mark = if selected == Some(position) { "*" } else { "" };
                format!("{}{mark}", line(self.saved(cx), row))
            })
            .collect()
    }

    pub fn sign_in_with(&mut self, sign_in: SignInToAws) {
        self.services.sign_in_to_aws = sign_in;
    }

    /// The line below the first connection.
    pub fn press_note(&mut self, cx: &mut Context<Self>) {
        self.select_at(1, cx);
        self.activate(cx);
    }

    pub fn in_front(&self) -> Option<&super::InFront> {
        self.in_front.as_ref()
    }

    pub fn is_working(&self) -> bool {
        self.links.values().any(|link| link.work.is_some())
    }

    /// What each connection row adds to its name, in the order of the list.
    pub fn statuses(&self) -> Vec<Status> {
        self.rows
            .iter()
            .filter_map(|row| match row {
                Row::Connection { id, .. } => Some(self.links.get(id)?.status()),
                Row::Folder(_) | Row::Object { .. } | Row::Note { .. } | Row::ChangedOutside(_) => {
                    None
                }
            })
            .collect()
    }

    pub fn query_button(&self, position: usize) -> Point<Pixels> {
        let list = self.scroll.0.borrow().base_handle.bounds();
        point(list.right() - px(20.), self.place_in_row(position, 0.5).y)
    }

    /// A place in the window: this far down the row, from 0 to 1.
    pub fn place_in_row(&self, position: usize, fraction: f32) -> Point<Pixels> {
        let list = self.scroll.0.borrow().base_handle.bounds();
        let rows = f32::from(u16::try_from(position).unwrap()) + fraction;
        list.origin + point(px(60.), ROW_HEIGHT * rows)
    }
}
