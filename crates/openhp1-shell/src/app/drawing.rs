//! Draws finished frames on another thread while the next game tick runs.

use std::thread::JoinHandle;

use openhp1_render::{RenderStats, Renderer};
use wgpu::CurrentSurfaceTexture;

use super::presentation::Presentation;

/// Everything a frame is drawn with.
pub(super) struct Painter {
    pub(super) device: wgpu::Device,
    pub(super) queue: wgpu::Queue,
    pub(super) surface: wgpu::Surface<'static>,
    pub(super) config: wgpu::SurfaceConfiguration,
    /// The window had no frame to draw to when last asked.
    pub(super) hidden: bool,
    pub(super) presentation: Presentation,
    pub(super) renderer: Renderer,
    pub(super) egui_renderer: egui_wgpu::Renderer,
    /// Of the last drawn frame.
    pub(super) stats: RenderStats,
    /// What went wrong while drawing, for the game to report.
    pub(super) error: Option<String>,
}

impl Painter {
    /// The window's next frame, or `None` while the window shows none.
    pub(super) fn next_frame(&mut self) -> Option<wgpu::SurfaceTexture> {
        let frame = match self.surface.get_current_texture() {
            CurrentSurfaceTexture::Success(frame) => Some(frame),
            CurrentSurfaceTexture::Suboptimal(frame) => {
                self.surface.configure(&self.device, &self.config);
                Some(frame)
            }
            CurrentSurfaceTexture::Lost | CurrentSurfaceTexture::Outdated => {
                self.surface.configure(&self.device, &self.config);
                None
            }
            CurrentSurfaceTexture::Timeout | CurrentSurfaceTexture::Occluded => None,
            CurrentSurfaceTexture::Validation => {
                self.error = Some("wgpu rejected the game surface".to_owned());
                None
            }
        };
        self.hidden = frame.is_none();
        frame
    }

    /// Submits the buffer and texture writes queued this frame when no frame
    /// is drawn. wgpu holds queued writes until the next submit, so a hidden
    /// or occluded window would otherwise accumulate every frame's vertex
    /// upload in memory.
    pub(super) fn submit_pending_writes(&self) {
        self.queue.submit(std::iter::empty());
    }
}

/// The painter, or the frame it is busy with.
///
/// Encoding a frame and translating it for the driver takes milliseconds that
/// the next tick need not wait for. The painter is only reachable through
/// [`Self::wait`], so whatever a tick changes cannot leak into the frame
/// before it.
pub(super) struct Drawing {
    painter: Option<Box<Painter>>,
    frame: Option<JoinHandle<Box<Painter>>>,
}

impl Drawing {
    pub(super) fn new(painter: Painter) -> Self {
        Self {
            painter: Some(Box::new(painter)),
            frame: None,
        }
    }

    /// The painter, once the last frame is presented.
    pub(super) fn wait(&mut self) -> &mut Painter {
        if let Some(frame) = self.frame.take() {
            match frame.join() {
                Ok(painter) => self.painter = Some(painter),
                Err(panic) => std::panic::resume_unwind(panic),
            }
        }
        self.painter
            .as_mut()
            .expect("the painter is back once its frame is done")
    }

    /// Draws a frame with `draw` on another thread. Each frame gets its own
    /// thread because ending one also releases the objects the graphics
    /// driver autoreleased on it.
    pub(super) fn start(&mut self, draw: impl FnOnce(&mut Painter) + Send + 'static) {
        self.wait();
        let Some(mut painter) = self.painter.take() else {
            return;
        };
        self.frame = Some(std::thread::spawn(move || {
            draw(&mut painter);
            painter
        }));
    }
}

impl Drop for Drawing {
    fn drop(&mut self) {
        // The window's surface must outlive the frame that shows on it.
        if let Some(frame) = self.frame.take() {
            let _ = frame.join();
        }
    }
}
