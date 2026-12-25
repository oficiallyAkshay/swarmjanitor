//! A folder's owner is read from every reader's answer: alive wins, then over, then nobody, and no reader is unknown.

use swarmjanitor::owners::{owner_from_readers, Answer, Item, Reader};
use swarmjanitor::types::OwnerAnswer;

struct Says(Answer);

impl Reader for Says {
    fn ask_item(&mut self, _item: &Item) -> Answer {
        self.0.clone()
    }
}

fn read(answers: Vec<Answer>) -> OwnerAnswer {
    let mut says: Vec<Says> = answers.into_iter().map(Says).collect();
    let mut readers: Vec<&mut dyn Reader> = says.iter_mut().map(|s| s as &mut dyn Reader).collect();
    owner_from_readers(&mut readers, &Item::default())
}

#[test]
fn a_live_session_wins_over_a_finished_one() {
    let owner = read(vec![Answer::yes(), Answer::no("its session runs")]);
    assert_eq!(
        owner,
        OwnerAnswer::Mine {
            who: "its session runs".into()
        }
    );
}

#[test]
fn a_finished_session_makes_the_owner_over() {
    let owner = read(vec![Answer::NotMine, Answer::yes_because("archived")]);
    assert_eq!(
        owner,
        OwnerAnswer::Over {
            who: "archived".into()
        }
    );
}

#[test]
fn readers_that_claim_nothing_say_not_mine_and_no_readers_say_unknown() {
    assert_eq!(
        read(vec![Answer::NotMine, Answer::NotMine]),
        OwnerAnswer::NotMine
    );
    assert_eq!(read(vec![]), OwnerAnswer::Unknown);
}
