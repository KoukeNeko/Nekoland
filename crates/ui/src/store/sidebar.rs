use super::pling::Look;
use nekoland_ui::store::sources::{Repository, STANDARD};

#[derive(Clone)]
pub(super) enum Place {
    Explore,
    Browsers,
    Installed,
    Updates,
    Look(Look),
    Source(&'static str),
    Repository(Repository),
}

pub(super) struct Item {
    pub place: Place,
    pub label: String,
    pub header: Option<&'static str>,
}

pub(super) fn items(repos: Vec<Repository>) -> Vec<Item> {
    let mut rows = Vec::new();
    let mut add = |place, label: &str, header| {
        rows.push(Item {
            place,
            label: label.into(),
            header,
        })
    };
    add(Place::Explore, "探索", None);
    add(Place::Browsers, "瀏覽器", None);
    add(Place::Installed, "已安裝", None);
    add(Place::Updates, "更新", None);
    for (i, look) in [Look::Icons, Look::Cursors].into_iter().enumerate() {
        add(Place::Look(look), look.name(), (i == 0).then_some("外觀"));
    }
    for (i, (label, id)) in STANDARD.iter().enumerate() {
        add(Place::Source(id), label, (i == 0).then_some("來源"));
    }
    for (i, repo) in repos.into_iter().enumerate() {
        rows.push(Item {
            label: repo.name.clone(),
            place: Place::Repository(repo),
            header: (i == 0).then_some("其他套件庫"),
        });
    }
    rows
}

impl Place {
    fn key(&self) -> Option<&'static str> {
        Some(match self {
            Self::Explore => "explore",
            Self::Browsers => "browsers",
            Self::Installed => "installed",
            Self::Updates => "updates",
            Self::Look(Look::Icons) => "icons",
            Self::Look(Look::Cursors) => "cursors",
            Self::Source(_) | Self::Repository(_) => return None,
        })
    }
}

pub(super) fn index(rows: &[Item], key: &str) -> i32 {
    let find = |name| rows.iter().position(|item| item.place.key() == Some(name));
    key.parse()
        .unwrap_or_else(|_| find(key).or_else(|| find("explore")).unwrap_or_default() as i32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn named_pages_follow_the_actual_order() {
        let mut rows = items(vec![]);
        rows.swap(0, 3);
        rows.swap(2, 4);
        assert_eq!(index(&rows, "updates"), 0);
        assert_eq!(index(&rows, "icons"), 2);
        assert_eq!(index(&rows, "unknown"), 3);
        assert_eq!(index(&rows, "1"), 1);
    }

    #[test]
    fn built_in_pages_keep_numeric_shortcuts() {
        let rows = items(vec![]);
        let keys: Vec<_> = rows.iter().filter_map(|item| item.place.key()).collect();
        assert_eq!(
            keys,
            ["explore", "browsers", "installed", "updates", "icons", "cursors"]
        );
        assert_eq!(
            rows.iter().filter_map(|item| item.header).collect::<Vec<_>>(),
            ["外觀", "來源"]
        );
    }
}
