//! The points of a line. A picture is copied with every step that can be undone,
//! and most lines stay the same from one to the next, so copies share them.

use std::ops::{Deref, DerefMut};
use std::sync::Arc;

use super::Point;

/// Used like the list it holds. Changing it leaves its copies alone.
#[derive(Debug, Clone, Default)]
pub struct Line(Arc<Vec<Point>>);

impl From<Vec<Point>> for Line {
    fn from(points: Vec<Point>) -> Self {
        Self(Arc::new(points))
    }
}

impl Deref for Line {
    type Target = Vec<Point>;

    fn deref(&self) -> &Vec<Point> {
        &self.0
    }
}

impl DerefMut for Line {
    fn deref_mut(&mut self) -> &mut Vec<Point> {
        Arc::make_mut(&mut self.0)
    }
}

impl PartialEq for Line {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0) || self.0 == other.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::photo::{History, Kind, Mark, Photo, Rub, FIRST};

    #[test]
    fn copies_share_their_points_until_one_changes() {
        let one = Line::from(vec![[1.0, 2.0], [3.0, 4.0]]);
        let mut two = one.clone();
        assert!(Arc::ptr_eq(&one.0, &two.0) && one == two);
        two[1] = [5.0, 6.0];
        assert!(one[1] == [3.0, 4.0] && one != two);
    }

    #[test]
    fn steps_and_the_eraser_do_not_copy_lines() {
        let mut photo = Photo::new((200, 100));
        for id in 1..=3 {
            photo.add(Mark::new(id, Kind::Line, vec![[20.0, 50.0], [180.0, 50.0]], [255, 0, 0], 8.0));
        }
        let mut h = History::new(photo);
        h.change(|p| assert!(p.rub(FIRST, &Rub { points: vec![[100.0, 20.0], [100.0, 80.0]].into(), width: 20.0 })));
        let rubs: Vec<Line> = h.now().marks.iter().map(|m| m.rubs[0].points.clone()).collect();
        assert!(rubs.iter().all(|r| Arc::ptr_eq(&r.0, &rubs[0].0)));
        let before = h.now().clone();
        h.change(|p| p.marks[0].shift([0.0, 5.0]));
        let (now, old) = (&h.now().marks, &before.marks);
        assert!(now[0] != old[0] && Arc::ptr_eq(&now[1].points.0, &old[1].points.0));
        h.undo();
        assert_eq!(h.now(), &before);
    }
}
