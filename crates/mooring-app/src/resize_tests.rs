use super::*;

const START: (f64, f64, f64, f64) = (100.0, 200.0, 1280.0, 853.0);
const MIN: (f64, f64) = (980.0, 620.0);

#[test]
fn the_east_edge_only_changes_width() {
    assert_eq!(
        frame(Edge::East, START, (40.0, 30.0), MIN),
        (100.0, 200.0, 1320.0, 853.0)
    );
}

#[test]
fn the_south_edge_only_changes_height() {
    assert_eq!(
        frame(Edge::South, START, (40.0, 30.0), MIN),
        (100.0, 200.0, 1280.0, 883.0)
    );
}

#[test]
fn the_west_edge_keeps_the_right_side_still() {
    assert_eq!(
        frame(Edge::West, START, (40.0, 0.0), MIN),
        (140.0, 200.0, 1240.0, 853.0)
    );
}

#[test]
fn the_north_edge_keeps_the_bottom_still() {
    assert_eq!(
        frame(Edge::North, START, (0.0, 40.0), MIN),
        (100.0, 240.0, 1280.0, 813.0)
    );
}

#[test]
fn a_corner_moves_both_axes() {
    assert_eq!(
        frame(Edge::NorthWest, START, (40.0, 40.0), MIN),
        (140.0, 240.0, 1240.0, 813.0)
    );
}

#[test]
fn the_minimum_size_stops_the_left_and_top_edges() {
    let shrunk = frame(Edge::NorthWest, START, (900.0, 900.0), MIN);
    assert_eq!(shrunk, (400.0, 433.0, 980.0, 620.0));
}

#[test]
fn the_minimum_size_stops_the_right_and_bottom_edges() {
    let shrunk = frame(Edge::SouthEast, START, (-900.0, -900.0), MIN);
    assert_eq!(shrunk, (100.0, 200.0, 980.0, 620.0));
}
