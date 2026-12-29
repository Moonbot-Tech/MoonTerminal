//! Native client fixture for the image viewer.
use super::*;

/// Mount the real image viewer directly in a nonactivating snapshot client.
pub(in crate::problem_report::view) fn snapshot_viewer(
    session: Session,
    shot: Shot,
    app: &mut App,
) -> AnyView {
    let image = selected(&session.borrow().draft, shot).expect("included test shot");
    app.new(|cx| Enlargement {
        focus: cx.focus_handle(),
        image,
        session,
        shot,
    })
    .into()
}
