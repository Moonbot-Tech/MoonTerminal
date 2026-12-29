//! The native capture boundary. Window eligibility and refusal semantics live in covers.
use super::super::{
    covers::{self, ReportWindow},
    model::NoPicture,
};
use crate::Backend;
use gpui::AnyWindowHandle;

/// Unknown and credential-bearing tools are never offered.
pub(super) fn eligibility(b: &Backend, handle: AnyWindowHandle) -> Option<Result<(), NoPicture>> {
    match covers::kind_of(b, handle) {
        ReportWindow::Never => None,
        _ if cfg!(not(any(windows, target_os = "macos"))) => Some(Err(NoPicture::Unsupported)),
        ReportWindow::NotYet(_) => Some(Err(NoPicture::Unproven(None))),
        ReportWindow::Group | ReportWindow::Panel | ReportWindow::Chart | ReportWindow::Trade => {
            Some(Ok(()))
        }
    }
}

#[cfg(any(windows, target_os = "macos"))]
pub(super) use supported::*;

#[cfg(any(windows, target_os = "macos"))]
mod supported {
    use super::*;
    use crate::problem_report::{capture, covers::Refusal};
    use gpui::App;

    #[cfg(windows)]
    pub(crate) type Native = isize;
    #[cfg(target_os = "macos")]
    pub(crate) type Native = Box<dyn Fn(capture::StillSender) + Send>;

    /// Preserve a coverage refusal even when no native stamp could be read.
    pub(in crate::problem_report::work) fn reason(r: Refusal) -> NoPicture {
        match r {
            Refusal::UnreadableStamp => NoPicture::SmallScale,
            Refusal::UnwrappedLayer => NoPicture::OpenLayer,
            Refusal::UnverifiedSurface(name) => NoPicture::Unproven(Some(name)),
            Refusal::WrongWindow => NoPicture::Unproven(None),
            _ => NoPicture::NotReadable,
        }
    }

    /// Take one independent guard per eligible window.
    pub(crate) fn start(
        window: &mut gpui::Window,
        cx: &mut App,
    ) -> Result<covers::Armed, NoPicture> {
        covers::arm(window, cx).map_err(reason)
    }

    /// Finish on the UI thread after the native read and before the next arm.
    pub(crate) fn finish(
        guard: covers::Armed,
        window: &mut gpui::Window,
        cx: &App,
    ) -> Result<covers::CoverMap, NoPicture> {
        guard.take_union(window, cx).map_err(reason)
    }

    /// A frame code from another window cannot certify this client.
    pub(crate) fn picture(
        job: &mut capture::Job,
        native: &Native,
        scale: f32,
        numbers: &covers::FrameNumbers,
    ) -> Result<capture::RawShot, NoPicture> {
        #[cfg(windows)]
        let native = *native;
        job.picture(native, scale, numbers)
    }
}
