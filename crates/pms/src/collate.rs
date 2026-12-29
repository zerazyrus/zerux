//! `String.prototype.localeCompare` with the default (root) ICU collation, as Node runs it.

use std::cmp::Ordering;
use std::sync::LazyLock;

use icu_collator::options::CollatorOptions;
use icu_collator::{Collator, CollatorBorrowed};

static COLLATOR: LazyLock<CollatorBorrowed<'static>> = LazyLock::new(|| {
    Collator::try_new(Default::default(), CollatorOptions::default())
        .expect("compiled root collation data")
});

pub fn locale_compare(a: &str, b: &str) -> Ordering {
    COLLATOR.compare(a, b)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn orders_vietnamese_names_like_icu() {
        let mut names = vec!["Đặng Văn B", "Bùi Văn Mẫu", "an", "Ánh", "Zed", "Ân"];
        names.sort_by(|a, b| locale_compare(a, b));
        // Expected order taken from Node: names.sort((a, b) => a.localeCompare(b)).
        assert_eq!(names, ["an", "Ân", "Ánh", "Bùi Văn Mẫu", "Đặng Văn B", "Zed"]);
    }
}
