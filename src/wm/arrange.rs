//! Where the window commands put a window, as Rectangle does on the Mac: halves, quarters,
//! thirds, fourths and sixths of the usable area, its height, its middle, a little larger
//! or smaller, or against one of its edges; and where a window dragged to the display's
//! edge goes.
//!
//! Only arithmetic on rectangles, so that it can be tried without a compositor.

use smithay::utils::{Logical, Point, Rectangle, Size};

/// A part of the usable area, as the fractions of it its left, top, right and bottom edges
/// are at.
pub type Part = [f64; 4];

/// What a window command does to a window's frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Arrangement {
    /// Over a part of the usable area.
    Part(Part),
    /// The whole usable area, as the window's own maximize does.
    Maximize,
    /// The usable area's full height, where the window already is across.
    MaximizeHeight,
    /// In the middle of the usable area, its size kept.
    Center,
    /// Larger by this many points on each side, or smaller when negative.
    Resize(i32),
    /// Against an edge of the usable area, its size kept.
    Move(Direction),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Direction {
    Left,
    Right,
    Up,
    Down,
}

const THIRD: f64 = 1.0 / 3.0;
const TWO_THIRDS: f64 = 2.0 / 3.0;
/// How much of the height the terminal's drop-down window takes.
const DROP_DOWN_SHARE: f64 = 0.45;

/// How far Rectangle's 「Make Larger」 and 「Make Smaller」 move each edge.
const RESIZE_STEP: i32 = 30;
/// No smaller than this does a window get made.
pub const MIN_SIZE: i32 = 120;
/// The widest gap left between windows, and around them.
pub const MAX_GAP: i32 = 64;

/// What each window command does, by the name the launcher, the menu bar and the shortcuts
/// give it.
pub fn arrangement(command: &str) -> Option<Arrangement> {
    let part = |part: Part| Some(Arrangement::Part(part));
    match command {
        "left" => part([0.0, 0.0, 0.5, 1.0]),
        "right" => part([0.5, 0.0, 1.0, 1.0]),
        "top" => part([0.0, 0.0, 1.0, 0.5]),
        "bottom" => part([0.0, 0.5, 1.0, 1.0]),
        "center-half" => part([0.25, 0.0, 0.75, 1.0]),
        "top-left" => part([0.0, 0.0, 0.5, 0.5]),
        "top-right" => part([0.5, 0.0, 1.0, 0.5]),
        "bottom-left" => part([0.0, 0.5, 0.5, 1.0]),
        "bottom-right" => part([0.5, 0.5, 1.0, 1.0]),
        "first-third" => part([0.0, 0.0, THIRD, 1.0]),
        "center-third" => part([THIRD, 0.0, TWO_THIRDS, 1.0]),
        "last-third" => part([TWO_THIRDS, 0.0, 1.0, 1.0]),
        "first-two-thirds" => part([0.0, 0.0, TWO_THIRDS, 1.0]),
        "center-two-thirds" => part([1.0 / 6.0, 0.0, 5.0 / 6.0, 1.0]),
        "last-two-thirds" => part([THIRD, 0.0, 1.0, 1.0]),
        "first-fourth" => part([0.0, 0.0, 0.25, 1.0]),
        "second-fourth" => part([0.25, 0.0, 0.5, 1.0]),
        "third-fourth" => part([0.5, 0.0, 0.75, 1.0]),
        "last-fourth" => part([0.75, 0.0, 1.0, 1.0]),
        "first-three-fourths" => part([0.0, 0.0, 0.75, 1.0]),
        "last-three-fourths" => part([0.25, 0.0, 1.0, 1.0]),
        "top-left-sixth" => part([0.0, 0.0, THIRD, 0.5]),
        "top-center-sixth" => part([THIRD, 0.0, TWO_THIRDS, 0.5]),
        "top-right-sixth" => part([TWO_THIRDS, 0.0, 1.0, 0.5]),
        "bottom-left-sixth" => part([0.0, 0.5, THIRD, 1.0]),
        "bottom-center-sixth" => part([THIRD, 0.5, TWO_THIRDS, 1.0]),
        "bottom-right-sixth" => part([TWO_THIRDS, 0.5, 1.0, 1.0]),
        "almost-maximize" => part([0.05, 0.05, 0.95, 0.95]),
        // The terminal's drop-down window, as Nekominal's: across the top, under half the height.
        "drop-down" => part([0.0, 0.0, 1.0, DROP_DOWN_SHARE]),
        "maximize" => Some(Arrangement::Maximize),
        "maximize-height" => Some(Arrangement::MaximizeHeight),
        "center" => Some(Arrangement::Center),
        "larger" => Some(Arrangement::Resize(RESIZE_STEP)),
        "smaller" => Some(Arrangement::Resize(-RESIZE_STEP)),
        "move-left" => Some(Arrangement::Move(Direction::Left)),
        "move-right" => Some(Arrangement::Move(Direction::Right)),
        "move-up" => Some(Arrangement::Move(Direction::Up)),
        "move-down" => Some(Arrangement::Move(Direction::Down)),
        _ => None,
    }
}

/// The sizes a half or a quarter goes through when its command is given again, as
/// Rectangle's do: a half, two thirds, a third, and a half again.
const CYCLE: [f64; 3] = [0.5, TWO_THIRDS, THIRD];

/// `part` the `step`th time its command is given in a row. A half or a quarter against a
/// side changes how far it reaches from that side; other parts stay as they are.
pub fn cycled(part: Part, step: usize) -> Part {
    let reach = CYCLE[step % CYCLE.len()];
    let [left, top, right, bottom] = part;
    let is_half = |from: f64, to: f64| ((to - from) - 0.5).abs() < f64::EPSILON;
    if is_half(left, right) {
        if left == 0.0 {
            return [0.0, top, reach, bottom];
        }
        if right == 1.0 {
            return [1.0 - reach, top, 1.0, bottom];
        }
    } else if left == 0.0 && right == 1.0 && is_half(top, bottom) {
        if top == 0.0 {
            return [left, 0.0, right, reach];
        }
        if bottom == 1.0 {
            return [left, 1.0 - reach, right, 1.0];
        }
    }
    part
}

/// Where `part` of `area` is, with `gap` points left around the area's edge and half of it
/// on each side of an edge inside it, so that windows side by side are `gap` apart.
pub fn part_rect(area: Rectangle<i32, Logical>, part: Part, gap: i32) -> Rectangle<i32, Logical> {
    let [left, top, right, bottom] = part;
    let at = |fraction: f64, length: i32| (fraction * f64::from(length)).round() as i32;
    let inset = |fraction: f64| {
        if fraction <= 0.0 || fraction >= 1.0 {
            gap
        } else {
            gap / 2
        }
    };
    let x0 = area.loc.x + at(left, area.size.w) + inset(left);
    let y0 = area.loc.y + at(top, area.size.h) + inset(top);
    let x1 = area.loc.x + at(right, area.size.w) - inset(right);
    let y1 = area.loc.y + at(bottom, area.size.h) - inset(bottom);
    Rectangle::new(
        Point::from((x0, y0)),
        Size::from(((x1 - x0).max(1), (y1 - y0).max(1))),
    )
}

/// The part of `area` that `rect` is, `part_rect` the other way: a side within `gap` of the
/// area's is at it.
pub fn part_of(area: Rectangle<i32, Logical>, rect: Rectangle<i32, Logical>, gap: i32) -> Part {
    let share = |from: i32, length: i32, half: i32| {
        if from <= gap {
            0.0
        } else if from >= length - gap {
            1.0
        } else {
            f64::from(from + half) / f64::from(length.max(1))
        }
    };
    let (x, y) = (rect.loc.x - area.loc.x, rect.loc.y - area.loc.y);
    [
        share(x, area.size.w, -(gap / 2)),
        share(y, area.size.h, -(gap / 2)),
        share(x + rect.size.w, area.size.w, gap / 2),
        share(y + rect.size.h, area.size.h, gap / 2),
    ]
}

/// Whether two parts share some of the area.
pub fn overlaps(a: Part, b: Part) -> bool {
    a[0] < b[2] && b[0] < a[2] && a[1] < b[3] && b[1] < a[3]
}

/// `part` drawn back to the edges of the parts `others` fill, so that it fills the gap they
/// leave rather than going under them: one reaching across its whole height ends it across,
/// one across its whole width ends it down. Kept as it is when one covers it, or when what
/// would be left is too narrow to use.
pub fn fit_beside(part: Part, others: &[Part]) -> Part {
    let [mut left, mut top, mut right, mut bottom] = part;
    for &other @ [l, t, r, b] in others {
        if !overlaps([left, top, right, bottom], other) {
            continue;
        }
        if t <= top && b >= bottom {
            if l > left {
                right = l;
            } else if r < right {
                left = r;
            }
        } else if l <= left && r >= right {
            if t > top {
                bottom = t;
            } else if b < bottom {
                top = b;
            }
        }
    }
    if right - left < 0.1 || bottom - top < 0.1 {
        return part;
    }
    // As Windows sizes a snapped window to the room there is, an edge at the middle goes on
    // to the window beyond it; across first, then down, the same way turned over.
    let turned = |[l, t, r, b]: Part| [t, l, b, r];
    let across = grown_across([left, top, right, bottom], others);
    let others_turned: Vec<Part> = others.iter().copied().map(turned).collect();
    turned(grown_across(turned(across), &others_turned))
}

/// `part` with a side at the middle of the area taken as far as the nearest of `others`
/// beyond it that reaches across its whole height, when nothing lies between them. Only the
/// middle: a third beside a third leaves the one between them.
fn grown_across(part: Part, others: &[Part]) -> Part {
    let [mut left, top, mut right, bottom] = part;
    let at_middle = |edge: f64| (edge - 0.5).abs() < SAME_EDGE;
    let beside = others.iter().filter(|other| other[1] <= top && other[3] >= bottom);
    let is_clear = |from: f64, to: f64| !others.iter().any(|&other| overlaps([from, top, to, bottom], other));
    if at_middle(right) {
        let nearest = beside.clone().map(|other| other[0]).filter(|&l| l > right).min_by(f64::total_cmp);
        right = nearest.filter(|&l| is_clear(right, l)).unwrap_or(right);
    }
    if at_middle(left) {
        let nearest = beside.map(|other| other[2]).filter(|&r| r < left).max_by(f64::total_cmp);
        left = nearest.filter(|&r| is_clear(r, left)).unwrap_or(left);
    }
    [left, top, right, bottom]
}

/// The area windows are arranged in, less `gap` on every side.
pub fn inset(area: Rectangle<i32, Logical>, gap: i32) -> Rectangle<i32, Logical> {
    part_rect(area, [0.0, 0.0, 1.0, 1.0], gap)
}

/// A window of `size` in the middle of `area`, its top left kept inside it.
pub fn centered(area: Rectangle<i32, Logical>, size: Size<i32, Logical>) -> Rectangle<i32, Logical> {
    let x = area.loc.x + (area.size.w - size.w).max(0) / 2;
    let y = area.loc.y + (area.size.h - size.h).max(0) / 2;
    Rectangle::new(Point::from((x, y)), size)
}

/// `frame` as tall as `area`, left where it is across.
pub fn full_height(area: Rectangle<i32, Logical>, frame: Rectangle<i32, Logical>) -> Rectangle<i32, Logical> {
    Rectangle::new(
        Point::from((frame.loc.x, area.loc.y)),
        Size::from((frame.size.w, area.size.h)),
    )
}

/// `frame` larger by `by` points on each side, or smaller when it is negative, inside
/// `area` and no smaller than a window is useful. An edge already against the area stays
/// there, so the window grows the other way, as Rectangle's does.
pub fn resized(
    area: Rectangle<i32, Logical>,
    frame: Rectangle<i32, Logical>,
    by: i32,
) -> Rectangle<i32, Logical> {
    let along = |from: i32, to: i32, low: i32, high: i32| {
        let (from, to) = if by > 0 {
            grow_span(from, to, (low, high), by)
        } else {
            shrink_span(from, to, (low, high), -by)
        };
        (from.max(low), to.min(high))
    };
    let (x0, x1) = along(
        frame.loc.x,
        frame.loc.x + frame.size.w,
        area.loc.x,
        area.loc.x + area.size.w,
    );
    let (y0, y1) = along(
        frame.loc.y,
        frame.loc.y + frame.size.h,
        area.loc.y,
        area.loc.y + area.size.h,
    );
    Rectangle::new(Point::from((x0, y0)), Size::from((x1 - x0, y1 - y0)))
}

/// A span `by` longer at each end; what one end has no room for goes to the other.
fn grow_span(from: i32, to: i32, (low, high): (i32, i32), by: i32) -> (i32, i32) {
    let room_before = (from - low).max(0);
    let room_after = (high - to).max(0);
    let before = by.min(room_before);
    let after = by.min(room_after);
    let extra_before = (by - after).min(room_before - before);
    let extra_after = (by - before).min(room_after - after);
    (from - before - extra_before, to + after + extra_after)
}

/// A span `by` shorter at each end, or at the far end alone when the other is against a
/// side, and never shorter than `MIN_SIZE`.
fn shrink_span(from: i32, to: i32, (low, high): (i32, i32), by: i32) -> (i32, i32) {
    let spare = (to - from - MIN_SIZE).max(0);
    match (from <= low, to >= high) {
        (true, false) => (from, to - by.min(spare)),
        (false, true) => (from + by.min(spare), to),
        _ => {
            let each = by.min(spare / 2);
            (from + each, to - each)
        }
    }
}

/// `frame` against one edge of `area`, as large as it was or as fits.
pub fn moved(
    area: Rectangle<i32, Logical>,
    frame: Rectangle<i32, Logical>,
    direction: Direction,
) -> Rectangle<i32, Logical> {
    let size = Size::from((frame.size.w.min(area.size.w), frame.size.h.min(area.size.h)));
    let clamp = |at: i32, length: i32, low: i32, span: i32| at.clamp(low, low + span - length);
    let mut loc = Point::from((
        clamp(frame.loc.x, size.w, area.loc.x, area.size.w),
        clamp(frame.loc.y, size.h, area.loc.y, area.size.h),
    ));
    match direction {
        Direction::Left => loc.x = area.loc.x,
        Direction::Right => loc.x = area.loc.x + area.size.w - size.w,
        Direction::Up => loc.y = area.loc.y,
        Direction::Down => loc.y = area.loc.y + area.size.h - size.h,
    }
    Rectangle::new(loc, size)
}

/// Where a window is, for the Win+arrow keys to go on from.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Placed {
    /// Where it was put by hand, or by its program.
    Free,
    Maximized,
    /// In a part of the usable area a command or a drag put it in.
    Part(Part),
}

/// What a Win+arrow key does to the window in front, as on Windows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Snap {
    /// Into the part a command names, on the display it is on.
    Put(&'static str),
    /// Into the part a command names on the next display that way, or on the same display
    /// when there is none, as Windows goes round to the other side.
    Beside(&'static str),
    Maximize,
    /// Back where it was before it was put anywhere.
    Restore,
    Minimize,
    Nothing,
}

/// Which end of the area a part reaches, along one way: both, the start alone, the end
/// alone, or neither.
#[derive(Clone, Copy, PartialEq)]
enum Reach {
    Full,
    Start,
    End,
    Middle,
}

fn reach_of(from: f64, to: f64) -> Reach {
    match (from <= SAME_EDGE, to >= 1.0 - SAME_EDGE) {
        (true, true) => Reach::Full,
        (true, false) => Reach::Start,
        (false, true) => Reach::End,
        (false, false) => Reach::Middle,
    }
}

/// What Win+arrow `direction` does to a window `placed` so, as Windows 10 and 11 have it:
/// Left and Right put it in that half, and from a half go on to the other display's far half,
/// round to this one's when there is none, or back where it was from the other side; Up
/// maximizes, or takes a half to its top quarter and a bottom quarter to its half; Down puts
/// a maximized window back, a half in its bottom quarter, a top quarter in its half, and
/// minimizes anything else.
// The table reads one direction at a time; merging the same answers across directions would hide which key gives which.
#[allow(clippy::match_same_arms)]
pub fn snap_key(placed: Placed, direction: Direction) -> Snap {
    use Reach::{End, Full, Start};
    let part = match placed {
        Placed::Free => {
            return match direction {
                Direction::Left => Snap::Put("left"),
                Direction::Right => Snap::Put("right"),
                Direction::Up => Snap::Maximize,
                Direction::Down => Snap::Minimize,
            };
        }
        Placed::Maximized => {
            return match direction {
                Direction::Left => Snap::Put("left"),
                Direction::Right => Snap::Put("right"),
                Direction::Up => Snap::Nothing,
                Direction::Down => Snap::Restore,
            };
        }
        Placed::Part(part) => part,
    };
    let [left, top, right, bottom] = part;
    match (direction, reach_of(left, right), reach_of(top, bottom)) {
        (Direction::Left, Start, Full) => Snap::Beside("right"),
        (Direction::Left, Start, Start) => Snap::Beside("top-right"),
        (Direction::Left, Start, End) => Snap::Beside("bottom-right"),
        (Direction::Left, End, Full) => Snap::Restore,
        (Direction::Left, End, Start) => Snap::Put("top-left"),
        (Direction::Left, End, End) => Snap::Put("bottom-left"),
        (Direction::Left, ..) => Snap::Put("left"),
        (Direction::Right, End, Full) => Snap::Beside("left"),
        (Direction::Right, End, Start) => Snap::Beside("top-left"),
        (Direction::Right, End, End) => Snap::Beside("bottom-left"),
        (Direction::Right, Start, Full) => Snap::Restore,
        (Direction::Right, Start, Start) => Snap::Put("top-right"),
        (Direction::Right, Start, End) => Snap::Put("bottom-right"),
        (Direction::Right, ..) => Snap::Put("right"),
        (Direction::Up, Start, Full) => Snap::Put("top-left"),
        (Direction::Up, End, Full) => Snap::Put("top-right"),
        (Direction::Up, Start, End) => Snap::Put("left"),
        (Direction::Up, End, End) => Snap::Put("right"),
        (Direction::Up, ..) => Snap::Maximize,
        (Direction::Down, Start, Full) => Snap::Put("bottom-left"),
        (Direction::Down, End, Full) => Snap::Put("bottom-right"),
        (Direction::Down, Start, Start) => Snap::Put("left"),
        (Direction::Down, End, Start) => Snap::Put("right"),
        (Direction::Down, Start | End, End) => Snap::Minimize,
        (Direction::Down, ..) => Snap::Restore,
    }
}

/// How far along an edge from a corner the pointer counts as in that corner.
const CORNER: f64 = 60.0;

/// The command for where a window let go of with the pointer at `pos` goes, as Windows'
/// snap areas: a corner to that quarter, the left or right edge to that half, and the top to
/// the whole area. None along the bottom, as on Windows, and away from the edges, which the
/// pointer cannot pass.
pub fn snap_command(display: Rectangle<f64, Logical>, pos: Point<f64, Logical>) -> Option<&'static str> {
    let (left, top) = (display.loc.x, display.loc.y);
    let (right, bottom) = (left + display.size.w, top + display.size.h);
    let at_left = pos.x < left + 1.0;
    let at_right = pos.x >= right - 1.0;
    let at_top = pos.y < top + 1.0;
    let at_bottom = pos.y >= bottom - 1.0;
    let near_left = pos.x < left + CORNER;
    let near_right = pos.x >= right - CORNER;
    let near_top = pos.y < top + CORNER;
    let near_bottom = pos.y >= bottom - CORNER;
    let command = if (at_left && near_top) || (at_top && near_left) {
        "top-left"
    } else if (at_right && near_top) || (at_top && near_right) {
        "top-right"
    } else if (at_left && near_bottom) || (at_bottom && near_left) {
        "bottom-left"
    } else if (at_right && near_bottom) || (at_bottom && near_right) {
        "bottom-right"
    } else if at_top {
        "maximize"
    } else if at_left {
        "left"
    } else if at_right {
        "right"
    } else {
        return None;
    };
    Some(command)
}

/// Where a window `size` wide that was dragged by `pointer`, while it was `frame`, goes as
/// it comes out of a half or the whole display at its earlier size: under the pointer at
/// the same share of its width, so the title bar stays in hand.
pub fn lifted(
    frame: Rectangle<i32, Logical>,
    pointer: Point<f64, Logical>,
    size: Size<i32, Logical>,
) -> Point<i32, Logical> {
    let share = if frame.size.w > 0 {
        ((pointer.x - f64::from(frame.loc.x)) / f64::from(frame.size.w)).clamp(0.0, 1.0)
    } else {
        0.5
    };
    let x = pointer.x - share * f64::from(size.w);
    Point::from((x.round() as i32, frame.loc.y))
}

/// A line parts of the area meet along, as the bar between two windows in the Mac's Split
/// View: moving it moves the edges against it of every part on either side.
#[derive(Clone, Debug, PartialEq)]
pub struct Seam {
    /// Up and down, between parts side by side, rather than across, between parts one over
    /// the other.
    pub upright: bool,
    /// Where it is, as a share of the area's width, or of its height when it goes across.
    pub at: f64,
    /// Where along it the parts meet, as shares the other way.
    pub from: f64,
    pub to: f64,
    /// The parts before it, left of it or above, and after it, by their place in the list.
    pub before: Vec<usize>,
    pub after: Vec<usize>,
}

/// How near two edges are to be the same one.
const SAME_EDGE: f64 = 1e-6;

/// Where along the seam's way a part starts and ends, then where it lies along the seam.
fn spans(part: &Part, upright: bool) -> ((f64, f64), (f64, f64)) {
    let [left, top, right, bottom] = *part;
    if upright {
        ((left, right), (top, bottom))
    } else {
        ((top, bottom), (left, right))
    }
}

/// The lines inside the area that `parts` meet along. Parts meeting along one line in pieces,
/// as four quarters do, share one seam, which moves them all.
pub fn seams(parts: &[Part]) -> Vec<Seam> {
    let mut seams: Vec<Seam> = Vec::new();
    for upright in [true, false] {
        for (i, a) in parts.iter().enumerate() {
            for (j, b) in parts.iter().enumerate() {
                let ((_, end), (a_from, a_to)) = spans(a, upright);
                let ((start, _), (b_from, b_to)) = spans(b, upright);
                if (end - start).abs() > SAME_EDGE || end <= SAME_EDGE || end >= 1.0 - SAME_EDGE {
                    continue;
                }
                let (from, to) = (a_from.max(b_from), a_to.min(b_to));
                if to - from <= SAME_EDGE {
                    continue;
                }
                let found = seams.iter_mut().find(|seam| {
                    seam.upright == upright
                        && (seam.at - end).abs() <= SAME_EDGE
                        && seam.from <= to + SAME_EDGE
                        && from <= seam.to + SAME_EDGE
                });
                let seam = match found {
                    Some(seam) => seam,
                    None => {
                        let idx = seams.len();
                        seams.push(Seam {
                            upright,
                            at: end,
                            from,
                            to,
                            before: Vec::new(),
                            after: Vec::new(),
                        });
                        &mut seams[idx]
                    }
                };
                seam.from = seam.from.min(from);
                seam.to = seam.to.max(to);
                if !seam.before.contains(&i) {
                    seam.before.push(i);
                }
                if !seam.after.contains(&j) {
                    seam.after.push(j);
                }
            }
        }
    }
    seams
}

/// How far `seam` can go: each part kept at least as wide, or as tall, as the first of its
/// `limits`, and no wider than the second, as shares of the area. Where it is when it cannot
/// move at all.
pub fn seam_range(seam: &Seam, parts: &[Part], limits: &[(f64, f64)]) -> (f64, f64) {
    let span = |index: usize| spans(&parts[index], seam.upright).0;
    let mut low = 0.0_f64;
    let mut high = 1.0_f64;
    for &index in &seam.before {
        let ((start, _), (least, most)) = (span(index), limits[index]);
        low = low.max(start + least);
        high = high.min(start + most);
    }
    for &index in &seam.after {
        let ((_, end), (least, most)) = (span(index), limits[index]);
        high = high.min(end - least);
        low = low.max(end - most);
    }
    if low > high {
        (seam.at, seam.at)
    } else {
        (low, high)
    }
}

/// Halfway between the far edges of the parts on either side, where a double click on the
/// bar between them puts it.
pub fn seam_middle(seam: &Seam, parts: &[Part]) -> f64 {
    let span = |index: usize| spans(&parts[index], seam.upright).0;
    let start = seam.before.iter().map(|&index| span(index).0).fold(1.0, f64::min);
    let end = seam.after.iter().map(|&index| span(index).1).fold(0.0, f64::max);
    (start + end) / 2.0
}

/// The parts with `seam` moved `to` there.
pub fn moved_seam(parts: &mut [Part], seam: &Seam, to: f64) {
    for &index in &seam.before {
        parts[index][if seam.upright { 2 } else { 3 }] = to;
    }
    for &index in &seam.after {
        parts[index][if seam.upright { 0 } else { 1 }] = to;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: i32, y: i32, w: i32, h: i32) -> Rectangle<i32, Logical> {
        Rectangle::new(Point::from((x, y)), Size::from((w, h)))
    }

    /// A 1200 by 900 area() under a 30-point menu bar.
    fn area() -> Rectangle<i32, Logical> {
        rect(0, 30, 1200, 900)
    }

    #[test]
    fn every_named_part_lies_inside_the_area() {
        for command in [
            "left",
            "right",
            "top",
            "bottom",
            "center-half",
            "top-left",
            "bottom-right",
            "first-third",
            "last-two-thirds",
            "center-two-thirds",
            "first-fourth",
            "last-three-fourths",
            "top-center-sixth",
            "bottom-right-sixth",
            "almost-maximize",
            "drop-down",
        ] {
            let Some(Arrangement::Part(part)) = arrangement(command) else {
                panic!("{command} is not a part");
            };
            let placed = part_rect(area(), part, 0);
            assert!(area().contains_rect(placed), "{command}: {placed:?}");
        }
        assert_eq!(arrangement("nothing"), None);
    }

    #[test]
    fn halves_cycle_through_two_thirds_and_a_third() {
        let left = [0.0, 0.0, 0.5, 1.0];
        assert_eq!(cycled(left, 0), left);
        assert_eq!(cycled(left, 1), [0.0, 0.0, TWO_THIRDS, 1.0]);
        assert_eq!(cycled(left, 2), [0.0, 0.0, THIRD, 1.0]);
        assert_eq!(cycled(left, 3), left);
        assert_eq!(cycled([0.5, 0.0, 1.0, 1.0], 1), [1.0 - TWO_THIRDS, 0.0, 1.0, 1.0]);
        assert_eq!(cycled([0.0, 0.5, 1.0, 1.0], 2), [0.0, 1.0 - THIRD, 1.0, 1.0]);
        assert_eq!(cycled([0.5, 0.5, 1.0, 1.0], 1), [1.0 - TWO_THIRDS, 0.5, 1.0, 1.0]);
    }

    #[test]
    fn parts_off_the_sides_do_not_cycle() {
        assert_eq!(cycled([0.25, 0.0, 0.75, 1.0], 1), [0.25, 0.0, 0.75, 1.0]);
        assert_eq!(cycled([0.0, 0.0, THIRD, 1.0], 1), [0.0, 0.0, THIRD, 1.0]);
    }

    #[test]
    fn gaps_are_whole_at_the_edge_and_shared_between_windows() {
        let left = part_rect(area(), [0.0, 0.0, 0.5, 1.0], 10);
        let right = part_rect(area(), [0.5, 0.0, 1.0, 1.0], 10);
        assert_eq!(left, rect(10, 40, 585, 880));
        assert_eq!(right, rect(605, 40, 585, 880));
        assert_eq!(right.loc.x - (left.loc.x + left.size.w), 10);
        assert_eq!(part_rect(area(), [0.0, 0.0, 1.0, 1.0], 0), area());
    }

    #[test]
    fn larger_grows_away_from_edges_it_is_against() {
        let frame = rect(0, 30, 600, 900);
        assert_eq!(resized(area(), frame, 30), rect(0, 30, 660, 900));
        let middle = rect(300, 300, 400, 300);
        assert_eq!(resized(area(), middle, 30), rect(270, 270, 460, 360));
        assert_eq!(resized(area(), middle, -30), rect(330, 330, 340, 240));
    }

    #[test]
    fn smaller_stops_at_a_useful_size() {
        let small = rect(300, 300, 130, 130);
        let shrunk = resized(area(), small, -30);
        assert_eq!(shrunk.size, Size::from((MIN_SIZE, MIN_SIZE)));
    }

    #[test]
    fn smaller_keeps_a_window_against_the_edge_it_is_at() {
        let left_half = rect(0, 30, 600, 900);
        let shrunk = resized(area(), left_half, -30);
        assert_eq!(shrunk.loc.x, 0);
        assert_eq!(shrunk.size.w, 570);
    }

    #[test]
    fn moving_keeps_the_size_and_meets_the_edge() {
        let frame = rect(300, 300, 400, 300);
        assert_eq!(moved(area(), frame, Direction::Left), rect(0, 300, 400, 300));
        assert_eq!(moved(area(), frame, Direction::Right), rect(800, 300, 400, 300));
        assert_eq!(moved(area(), frame, Direction::Up), rect(300, 30, 400, 300));
        assert_eq!(moved(area(), frame, Direction::Down), rect(300, 630, 400, 300));
        let too_wide = rect(-50, 300, 1500, 300);
        assert_eq!(moved(area(), too_wide, Direction::Up), rect(0, 30, 1200, 300));
    }

    #[test]
    fn the_part_a_rectangle_is_gives_the_rectangle_back() {
        for gap in [0, 8, 13] {
            for part in [
                [0.0, 0.0, 0.5, 1.0],
                [0.5, 0.0, 1.0, 0.5],
                [1.0 / 3.0, 0.0, 2.0 / 3.0, 1.0],
                [0.0, 0.37, 0.61, 1.0],
            ] {
                let rect = part_rect(area(), part, gap);
                assert_eq!(part_rect(area(), part_of(area(), rect, gap), gap), rect);
            }
        }
    }

    #[test]
    fn a_part_fills_the_gap_the_windows_beside_it_leave() {
        let left = [0.0, 0.0, 0.5, 1.0];
        // A right half made wider by the bar between them: the left one ends at it.
        assert_eq!(fit_beside(left, &[[0.46, 0.0, 1.0, 1.0]]), [0.0, 0.0, 0.46, 1.0]);
        // A narrower one: the half grows to meet it, as Windows' does, and a quarter too.
        assert_eq!(fit_beside(left, &[[0.6, 0.0, 1.0, 1.0]]), [0.0, 0.0, 0.6, 1.0]);
        assert_eq!(fit_beside([0.5, 0.0, 1.0, 1.0], &[[0.0, 0.0, 0.4, 1.0]]), [0.4, 0.0, 1.0, 1.0]);
        assert_eq!(fit_beside([0.0, 0.0, 0.5, 0.5], &[[0.6, 0.0, 1.0, 1.0]]), [0.0, 0.0, 0.6, 0.5]);
        // Down as across: a top half meets a shorter bottom one.
        assert_eq!(fit_beside([0.0, 0.0, 1.0, 0.5], &[[0.0, 0.7, 1.0, 1.0]]), [0.0, 0.0, 1.0, 0.7]);
        // Not past a window between them, nor a third into the one beside it.
        let between = [[0.5, 0.0, 0.6, 0.5], [0.7, 0.0, 1.0, 1.0]];
        assert_eq!(fit_beside(left, &between), left);
        let first_third = [0.0, 0.0, 1.0 / 3.0, 1.0];
        assert_eq!(fit_beside(first_third, &[[2.0 / 3.0, 0.0, 1.0, 1.0]]), first_third);
        // A window in the top right quarter leaves the right half its bottom.
        assert_eq!(
            fit_beside([0.5, 0.0, 1.0, 1.0], &[[0.5, 0.0, 1.0, 0.5]]),
            [0.5, 0.5, 1.0, 1.0]
        );
        // One already in the same half, or covering it, is taken to be replaced.
        assert_eq!(fit_beside(left, &[left]), left);
        assert_eq!(fit_beside(left, &[[0.0, 0.0, 1.0, 1.0]]), left);
        // Too little left to use.
        assert_eq!(fit_beside(left, &[[0.05, 0.0, 1.0, 1.0]]), left);
    }

    #[test]
    fn edges_and_corners_snap_to_their_parts() {
        let display = Rectangle::new((0.0, 0.0).into(), (1920.0, 1080.0).into());
        let at = |x, y| snap_command(display, (x, y).into());
        assert_eq!(at(0.0, 500.0), Some("left"));
        assert_eq!(at(1919.0, 500.0), Some("right"));
        assert_eq!(at(800.0, 0.0), Some("maximize"));
        assert_eq!(at(0.0, 10.0), Some("top-left"));
        assert_eq!(at(30.0, 0.0), Some("top-left"));
        assert_eq!(at(1919.0, 1079.0), Some("bottom-right"));
        assert_eq!(at(1900.0, 0.0), Some("top-right"));
        assert_eq!(at(0.0, 1060.0), Some("bottom-left"));
        assert_eq!(at(30.0, 1079.0), Some("bottom-left"));
        assert_eq!(at(960.0, 1079.0), None);
        assert_eq!(at(800.0, 500.0), None);
    }

    #[test]
    fn win_arrows_go_round_as_on_windows() {
        use Direction::{Down, Left, Right, Up};
        let part = |command| match arrangement(command) {
            Some(Arrangement::Part(part)) => Placed::Part(part),
            _ => panic!("{command}"),
        };
        // Left: a half, the other side's half round the display, then back where it was.
        assert_eq!(snap_key(Placed::Free, Left), Snap::Put("left"));
        assert_eq!(snap_key(part("left"), Left), Snap::Beside("right"));
        assert_eq!(snap_key(part("right"), Left), Snap::Restore);
        assert_eq!(snap_key(Placed::Maximized, Right), Snap::Put("right"));
        assert_eq!(snap_key(part("left"), Right), Snap::Restore);
        // Up and Down: maximize and back, minimize, and the quarters from a half.
        assert_eq!(snap_key(Placed::Free, Up), Snap::Maximize);
        assert_eq!(snap_key(Placed::Maximized, Up), Snap::Nothing);
        assert_eq!(snap_key(Placed::Maximized, Down), Snap::Restore);
        assert_eq!(snap_key(Placed::Free, Down), Snap::Minimize);
        assert_eq!(snap_key(part("left"), Up), Snap::Put("top-left"));
        assert_eq!(snap_key(part("right"), Down), Snap::Put("bottom-right"));
        assert_eq!(snap_key(part("top-left"), Down), Snap::Put("left"));
        assert_eq!(snap_key(part("bottom-right"), Up), Snap::Put("right"));
        assert_eq!(snap_key(part("bottom-left"), Down), Snap::Minimize);
        assert_eq!(snap_key(part("top-right"), Up), Snap::Maximize);
        // Quarters go across by row.
        assert_eq!(snap_key(part("top-right"), Left), Snap::Put("top-left"));
        assert_eq!(snap_key(part("bottom-left"), Left), Snap::Beside("bottom-right"));
        // A third from Snap Layouts counts as the side it is against.
        assert_eq!(snap_key(part("first-third"), Right), Snap::Restore);
        assert_eq!(snap_key(part("center-third"), Left), Snap::Put("left"));
        assert_eq!(snap_key(part("top"), Down), Snap::Restore);
    }

    #[test]
    fn a_lifted_window_stays_under_the_pointer_at_the_same_share() {
        let half = rect(0, 30, 1000, 900);
        let at = lifted(half, (250.0, 40.0).into(), Size::from((400, 300)));
        assert_eq!(at, Point::from((150, 30)));
    }

    #[test]
    fn centering_keeps_a_large_window_at_the_top_left() {
        assert_eq!(centered(area(), Size::from((400, 300))), rect(400, 330, 400, 300));
        assert_eq!(centered(area(), Size::from((2000, 300))).loc.x, 0);
        assert_eq!(
            full_height(area(), rect(100, 200, 300, 300)),
            rect(100, 30, 300, 900)
        );
        assert_eq!(inset(area(), 8), rect(8, 38, 1184, 884));
    }

    #[test]
    fn halves_side_by_side_meet_at_one_seam() {
        let seams = seams(&[[0.0, 0.0, 0.5, 1.0], [0.5, 0.0, 1.0, 1.0]]);
        assert_eq!(
            seams,
            vec![Seam {
                upright: true,
                at: 0.5,
                from: 0.0,
                to: 1.0,
                before: vec![0],
                after: vec![1],
            }]
        );
    }

    #[test]
    fn quarters_meet_at_a_seam_each_way_that_moves_them_all() {
        let quarters = [
            [0.0, 0.0, 0.5, 0.5],
            [0.5, 0.0, 1.0, 0.5],
            [0.0, 0.5, 0.5, 1.0],
            [0.5, 0.5, 1.0, 1.0],
        ];
        let seams = seams(&quarters);
        assert_eq!(seams.len(), 2);
        let upright = seams.iter().find(|seam| seam.upright).unwrap();
        assert_eq!((upright.from, upright.to), (0.0, 1.0));
        assert_eq!((upright.before.len(), upright.after.len()), (2, 2));
        let mut moved = quarters;
        moved_seam(&mut moved, upright, 0.6);
        assert_eq!(moved[0], [0.0, 0.0, 0.6, 0.5]);
        assert_eq!(moved[3], [0.6, 0.5, 1.0, 1.0]);
    }

    #[test]
    fn parts_apart_or_at_the_area_edge_have_no_seam() {
        assert!(seams(&[[0.0, 0.0, 0.4, 1.0], [0.5, 0.0, 1.0, 1.0]]).is_empty());
        assert!(seams(&[[0.0, 0.0, 0.5, 0.5], [0.5, 0.5, 1.0, 1.0]]).is_empty());
        assert!(seams(&[[0.0, 0.0, 1.0, 1.0]]).is_empty());
    }

    #[test]
    fn a_seam_stops_where_a_part_would_get_too_small_or_too_large() {
        let parts = [[0.0, 0.0, 0.5, 1.0], [0.5, 0.0, 1.0, 1.0]];
        let seam = &seams(&parts)[0];
        let free = (0.1, f64::INFINITY);
        assert_eq!(seam_range(seam, &parts, &[free, free]), (0.1, 0.9));
        assert_eq!(
            seam_range(seam, &parts, &[(0.1, 0.7), (0.4, f64::INFINITY)]),
            (0.1, 0.6)
        );
        // Neither can give way: the seam stays.
        assert_eq!(seam_range(seam, &parts, &[(0.6, 1.0), (0.6, 1.0)]), (0.5, 0.5));
    }

    #[test]
    fn a_double_clicked_seam_goes_halfway() {
        let parts = [[0.0, 0.0, 0.7, 1.0], [0.7, 0.0, 1.0, 1.0]];
        assert_eq!(seam_middle(&seams(&parts)[0], &parts), 0.5);
    }
}
