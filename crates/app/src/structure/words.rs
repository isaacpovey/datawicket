use gpui::SharedString;

use crate::grid::one_line;

/// A name or a definition on one line. Somebody else wrote it, so it can hold anything.
pub fn line(text: impl AsRef<str>) -> SharedString {
    one_line(text.as_ref())
}

/// Never says none or all of them when that is not so.
pub fn percent(share: f64) -> String {
    match share * 100. {
        percent if percent > 0. && percent < 1. => "<1%".to_owned(),
        percent if percent > 99. && percent < 100. => ">99%".to_owned(),
        percent => format!("{percent:.0}%"),
    }
}

pub fn share_of_documents(share: f64) -> String {
    match share * 100. {
        percent if percent < 1. => "Less than 1% of documents".to_owned(),
        percent if percent > 99. => "Nearly all documents".to_owned(),
        percent => format!("About {percent:.0}% of documents"),
    }
}
