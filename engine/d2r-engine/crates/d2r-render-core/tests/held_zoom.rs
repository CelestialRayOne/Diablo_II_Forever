//! The held zoom of the debug tools. A program of its own, because the camera is the same for the whole program.
use d2r_render_core::camera::zoom::viewer;

#[test]
fn a_held_zoom_goes_beyond_the_range_of_the_game_and_back() {
    let own = viewer::zoom();
    viewer::hold(Some(0.5));
    assert_eq!((viewer::step(1.), viewer::zoom(), viewer::held()), (0.5, 0.5, Some(0.5)));
    viewer::hold(None);
    assert_eq!((viewer::step(2.), viewer::zoom()), (own, own));
}
