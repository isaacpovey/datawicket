use super::{Page, Picked, Shown};

impl Shown {
    /// A script leaves its values at the end, and can print for a long time before that.
    pub(super) fn has_only_printed(&self) -> bool {
        let script = self.script.as_ref();
        script.is_some_and(|script| script.named.is_empty()) && !self.results.notices.is_empty()
    }

    pub(super) fn page_at_end(&self) -> Page {
        let has_notices = !self.results.notices.is_empty();
        let Some(script) = &self.script else {
            let has_grid = self.grids.iter().any(Option::is_some);
            return if has_notices && !has_grid {
                Page::Notices
            } else {
                self.page
            };
        };
        if self.failure.is_some() {
            return Page::Errors;
        }
        let picked = match &self.picked {
            Some(Picked::Value(label)) => script.latest(label).map(Page::Value),
            Some(Picked::Notices) if has_notices => Some(Page::Notices),
            Some(Picked::Notices) | None => None,
        };
        let or_else = if has_notices {
            Page::Notices
        } else {
            Page::Value(0)
        };
        picked
            .or_else(|| script.best().map(Page::Value))
            .unwrap_or(or_else)
    }

    pub(super) fn pick(&self) -> Option<Picked> {
        let script = self.script.as_ref()?;
        match self.page {
            Page::Value(position) => {
                let label = &script.named.get(position)?.name.label;
                Some(Picked::Value(label.clone()))
            }
            Page::Notices => Some(Picked::Notices),
            Page::Statement(_) | Page::Errors => None,
        }
    }
}
