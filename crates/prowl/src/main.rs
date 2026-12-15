//! Prowl entry point. M0: a winit + wgpu window showing a text view, in one of two spike
//! variants (spec 2.1): own wgpu renderer (default) or egui (`--egui`).
//!
//! Measurement (stderr on exit): key-to-present latency, CPU frame time (after swapchain acquire
//! to present), frame interval while animating.
//! Env: PROWL_PRESENT=fifo|mailbox|immediate, PROWL_FRAME_LATENCY=<n>, PROWL_BENCH_KEYS=<n> (exit after n keys).

use std::{future::Future, pin::pin, sync::Arc, task::{Context, Poll, Waker}, time::Instant};

use prowl_core::{latency::Samples, spike::{Move, SpikeView}, theme::Theme};
use prowl_render::TextRenderer;
use prowl_ui::EguiView;
use winit::{
    application::ApplicationHandler,
    event::{ElementState, WindowEvent},
    event_loop::{ActiveEventLoop, EventLoop},
    keyboard::{Key, NamedKey},
    platform::wayland::WindowAttributesExtWayland,
    window::{Window, WindowId},
};

const TEXT: &str = include_str!("../../../PROWL-SPEC.md");
const MAX_DT: f32 = 1.0 / 30.0;

/// wgpu's native futures resolve without a reactor; this avoids an executor dependency.
fn block_on<F: Future>(f: F) -> F::Output {
    let mut f = pin!(f);
    let mut cx = Context::from_waker(Waker::noop());
    loop {
        if let Poll::Ready(v) = f.as_mut().poll(&mut cx) {
            return v;
        }
        std::thread::yield_now();
    }
}

fn env<T: std::str::FromStr>(name: &str) -> Option<T> {
    std::env::var(name).ok()?.parse().ok()
}

enum View {
    Raw(TextRenderer),
    Egui(EguiView),
}

struct Gpu {
    window: Arc<Window>,
    surface: wgpu::Surface<'static>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    view: View,
}

struct App {
    egui: bool,
    theme: Theme,
    spike: SpikeView,
    gpu: Option<Gpu>,
    last_frame: Instant,
    was_animating: bool,
    key_at: Option<Instant>,
    key_to_present: Samples,
    frame_cpu: Samples,
    frame_interval: Samples,
    bench_keys: Option<usize>,
}

impl App {
    fn report(&self) {
        let mode = if self.egui { "egui" } else { "raw-wgpu" };
        let present = self.gpu.as_ref().map(|g| format!("{:?}", g.config.present_mode)).unwrap_or_default();
        eprintln!("[{mode} {present}] key->present {}", self.key_to_present.summary());
        eprintln!("[{mode} {present}] frame cpu    {}", self.frame_cpu.summary());
        eprintln!("[{mode} {present}] frame intvl  {}", self.frame_interval.summary());
    }
}

/// Throwaway spike keys for the raw variant. Not commands (the registry arrives in M2).
fn spike_move(key: &Key) -> Option<Move> {
    Some(match key {
        Key::Named(NamedKey::ArrowUp) => Move::Up,
        Key::Named(NamedKey::ArrowDown) => Move::Down,
        Key::Named(NamedKey::ArrowLeft) => Move::Left,
        Key::Named(NamedKey::ArrowRight) => Move::Right,
        Key::Named(NamedKey::PageUp) => Move::PageUp,
        Key::Named(NamedKey::PageDown) => Move::PageDown,
        Key::Character(c) => match c.as_str() {
            "k" => Move::Up,
            "j" => Move::Down,
            "h" => Move::Left,
            "l" => Move::Right,
            _ => return None,
        },
        _ => return None,
    })
}

impl ApplicationHandler for App {
    fn resumed(&mut self, el: &ActiveEventLoop) {
        if self.gpu.is_some() {
            return;
        }
        let window = Arc::new(el.create_window(Window::default_attributes().with_title("prowl").with_name("prowl", "prowl")).unwrap());
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_with_display_handle(Box::new(el.owned_display_handle())));
        let surface = instance.create_surface(window.clone()).unwrap();
        let adapter = block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            compatible_surface: Some(&surface),
            ..Default::default()
        }))
        .unwrap();
        let (device, queue) = block_on(adapter.request_device(&Default::default())).unwrap();
        let size = window.inner_size();
        let mut config = surface.get_default_config(&adapter, size.width.max(1), size.height.max(1)).unwrap();
        let caps = surface.get_capabilities(&adapter);
        config.format = caps.formats.iter().copied().find(|f| f.is_srgb()).unwrap_or(config.format);
        config.present_mode = match std::env::var("PROWL_PRESENT").as_deref() {
            Ok("mailbox") => wgpu::PresentMode::Mailbox,
            Ok("immediate") => wgpu::PresentMode::Immediate,
            _ => wgpu::PresentMode::Fifo,
        };
        config.desired_maximum_frame_latency = env("PROWL_FRAME_LATENCY").unwrap_or(config.desired_maximum_frame_latency);
        surface.configure(&device, &config);
        eprintln!("adapter: {:?} ({:?}), format {:?}, present {:?}", adapter.get_info().name, adapter.get_info().backend, config.format, config.present_mode);

        let scale = window.scale_factor() as f32;
        let view = if self.egui {
            View::Egui(EguiView::new(&window, &device, config.format, TEXT))
        } else {
            let r = TextRenderer::new(&device, &queue, config.format, TEXT, &self.theme, scale);
            self.spike.visible_rows = ((size.height as f32 - self.theme.padding * scale) / r.line_h).max(1.0) as usize;
            View::Raw(r)
        };
        self.gpu = Some(Gpu { window, surface, device, queue, config, view });
    }

    fn window_event(&mut self, el: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        let Some(gpu) = self.gpu.as_mut() else { return };
        if let View::Egui(e) = &mut gpu.view {
            let _ = e.state.on_window_event(&gpu.window, &event);
        }
        match event {
            WindowEvent::CloseRequested => {
                self.report();
                el.exit();
            }
            WindowEvent::Resized(size) => {
                gpu.config.width = size.width.max(1);
                gpu.config.height = size.height.max(1);
                gpu.surface.configure(&gpu.device, &gpu.config);
                if let View::Raw(r) = &gpu.view {
                    self.spike.visible_rows = ((size.height as f32 - self.theme.padding * gpu.window.scale_factor() as f32) / r.line_h).max(1.0) as usize;
                }
                gpu.window.request_redraw();
            }
            WindowEvent::KeyboardInput { event, .. } if event.state == ElementState::Pressed => {
                if event.logical_key == Key::Named(NamedKey::Escape) {
                    self.report();
                    el.exit();
                    return;
                }
                self.key_at.get_or_insert_with(Instant::now);
                if let (View::Raw(_), Some(m)) = (&gpu.view, spike_move(&event.logical_key)) {
                    self.spike.apply(m);
                }
                gpu.window.request_redraw();
            }
            WindowEvent::RedrawRequested => {
                let start = Instant::now();
                // After idle, time since the last frame is not animation time: cap it so the first step stays one frame long.
                let dt = (start - self.last_frame).as_secs_f32().min(MAX_DT);
                if self.was_animating {
                    self.frame_interval.0.push(dt * 1000.0);
                }
                self.last_frame = start;
                let frame = match gpu.surface.get_current_texture() {
                    wgpu::CurrentSurfaceTexture::Success(f) | wgpu::CurrentSurfaceTexture::Suboptimal(f) => f,
                    _ => {
                        gpu.surface.configure(&gpu.device, &gpu.config);
                        gpu.window.request_redraw();
                        return;
                    }
                };
                let work = Instant::now();
                let target = frame.texture.create_view(&Default::default());
                let size = [gpu.config.width, gpu.config.height];
                let animating = match &mut gpu.view {
                    View::Raw(r) => {
                        let a = self.spike.tick(dt, &self.theme);
                        r.render(&gpu.device, &gpu.queue, &target, size.map(|v| v as f32), &self.spike, &self.theme, gpu.window.scale_factor() as f32);
                        a
                    }
                    View::Egui(e) => e.frame(&gpu.window, &gpu.device, &gpu.queue, &target, size, &mut self.spike, &self.theme, dt),
                };
                gpu.window.pre_present_notify();
                gpu.queue.present(frame);
                let now = Instant::now();
                self.frame_cpu.0.push((now - work).as_secs_f32() * 1000.0);
                if let Some(k) = self.key_at.take() {
                    self.key_to_present.0.push((now - k).as_secs_f32() * 1000.0);
                }
                self.was_animating = animating;
                if animating {
                    gpu.window.request_redraw();
                }
                if self.bench_keys.is_some_and(|n| self.key_to_present.0.len() >= n) {
                    self.report();
                    el.exit();
                }
            }
            _ => {}
        }
    }
}

fn main() {
    let event_loop = EventLoop::new().unwrap();
    let mut app = App {
        egui: std::env::args().any(|a| a == "--egui"),
        theme: Theme::dark(),
        spike: SpikeView::new(TEXT),
        gpu: None,
        last_frame: Instant::now(),
        was_animating: false,
        key_at: None,
        key_to_present: Samples::default(),
        frame_cpu: Samples::default(),
        frame_interval: Samples::default(),
        bench_keys: env("PROWL_BENCH_KEYS"),
    };
    event_loop.run_app(&mut app).unwrap();
}
