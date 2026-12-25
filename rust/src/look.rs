//! The folder look: judges one folder with an owner read from the session records. `judge_folder` asks every owner
//! reader (`owners::owner_from_readers`) and hands the answer to the judge, so a folder is no longer judged with an
//! `Unknown` owner when a reader is there. With no reader the owner stays `Unknown` and the judge keeps the folder.
//! Reads only: the readers never start a program, and a `Remove` is never acted on.

use crate::judge::{judge_with, Look};
use crate::owners::{owner_from_readers, Item as OwnerItem, Reader};
use crate::types::{Folder, GitAnswer, Item, OwnerAnswer, Verdict};

/// The owner of one folder as the readers answer for its path.
pub fn folder_owner(readers: &mut [&mut dyn Reader], folder: &Folder) -> OwnerAnswer {
    let item = OwnerItem {
        path: folder.path.clone(),
        ..OwnerItem::default()
    };
    owner_from_readers(readers, &item)
}

/// The verdict for one folder, its owner read from `readers` and its git answer given by the caller.
pub fn judge_folder(
    readers: &mut [&mut dyn Reader],
    folder: &Folder,
    git: GitAnswer,
    look: &Look,
) -> Verdict {
    let owner = folder_owner(readers, folder);
    judge_with(&Item::Folder(folder.clone(), owner, git), look)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::owners::Answer;

    struct Fixed(Answer);
    impl Reader for Fixed {
        fn ask_item(&mut self, _item: &OwnerItem) -> Answer {
            self.0.clone()
        }
    }

    fn folder() -> Folder {
        Folder {
            path: "/tmp/made-up-folder".into(),
            mtime_ms: 0,
            size_bytes: 0,
        }
    }

    fn look() -> Look {
        Look {
            read: true,
            now_ms: 10_000_000_000,
            owners_readable: true,
            ..Look::default()
        }
    }

    #[test]
    fn a_live_owner_keeps_the_folder_and_says_why() {
        let mut live = Fixed(Answer::no("a session is open"));
        let mut over = Fixed(Answer::yes());
        let mut readers: Vec<&mut dyn Reader> = vec![&mut over, &mut live];
        let v = judge_folder(&mut readers, &folder(), GitAnswer::Unknown, &look());
        assert!(
            matches!(&v, Verdict::Keep(w) if w.contains("owner is alive")),
            "{v:?}"
        );
    }

    #[test]
    fn the_owner_comes_from_the_readers_not_unknown() {
        let mut over = Fixed(Answer::yes_because("its session"));
        let mut readers: Vec<&mut dyn Reader> = vec![&mut over];
        assert_eq!(
            folder_owner(&mut readers, &folder()),
            OwnerAnswer::Over {
                who: "its session".into()
            }
        );
        let mut none: Vec<&mut dyn Reader> = vec![];
        assert_eq!(folder_owner(&mut none, &folder()), OwnerAnswer::Unknown);
        let mut other = Fixed(Answer::NotMine);
        let mut readers: Vec<&mut dyn Reader> = vec![&mut other];
        assert_eq!(folder_owner(&mut readers, &folder()), OwnerAnswer::NotMine);
    }
}
