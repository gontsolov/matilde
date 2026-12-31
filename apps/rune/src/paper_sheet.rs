//! A real sheet of paper. Matilde opens with it: a ball grows from the middle of the window and
//! opens until it lies flat. A note moved to Trash goes the other way: its page, with the writing
//! on it, is crumpled into a ball that shrinks away.
//!
//! The paper was crumpled and opened in a simulation, and its light was traced, by
//! tools/paper; assets/paper.bin holds its poses. Each is held for a moment, like stop motion. This
//! draws them as triangles with depth, at the effect slot the welcome and the page leave for it.

use std::collections::HashMap;
use std::io::Read;
use std::sync::{Arc, LazyLock, Mutex};

use rune::compose::{Compositor, DeviceKey, Frame};
use rune::wgpu;

use crate::door::Sheet;
use crate::model::State;

/// The paper's effect slot. Its data is the paper's colour.
pub const SLOT: u32 = 1;
/// Everything in the window.
const WINDOW: &str = "root";

/// When the sheet lies flat over the whole window, in seconds from the start.
pub const FLAT: f64 = 1.2;
/// How long the opening was in the simulation. It plays a little faster than it was recorded.
const RECORDED: f64 = 1.6;
/// The recorded moment the opening begins with: a ball that is just about to give.
const GIVES: f64 = 0.3;
/// From here to here in the recording, the writing finds the place it has in the window.
const SETTLES: [f64; 2] = [1.0, 1.45];
/// New poses each second: few enough to see each one.
const POSES: f64 = 10.0;
/// The last creases ease out while the name is written.
pub const SMOOTH: f64 = 1.8;

/// When a deleted page is gone.
pub const CRUMPLED: f64 = 0.8;
/// What is left of its size in the last pose.
const SPECK: f64 = 0.04;
/// The recorded moment at which the ball is tightest.
const BALL: f64 = 0.16;

/// Half the sheet's width; its half height is 1.
const HALF: f32 = 1.512;
const SAMPLES: u32 = 4;
const TARGET: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;
const DEPTH: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;

static PAPER: LazyLock<Option<Paper>> = LazyLock::new(|| Paper::read(include_bytes!("../assets/paper.bin")));

/// Unpack the paper on a thread of its own while the window is still being made.
pub fn prepare() {
    std::thread::spawn(|| LazyLock::force(&PAPER));
}

type V3 = [f32; 3];

fn add(a: V3, b: V3) -> V3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn cross(a: V3, b: V3) -> V3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

struct Key {
    time: f32,
    pose: usize,
    turn: [f32; 4],
    place: V3,
    /// Lamp and sky from above, then lamp and sky from below, for every corner.
    light: Vec<[u8; 4]>,
    desk: Vec<u8>,
}

/// The recorded opening.
struct Paper {
    /// Which point every corner is at. Pieces of paper share no corners, so creases stay sharp.
    corners: Vec<u16>,
    faces: Vec<[u16; 3]>,
    poses: Vec<Vec<V3>>,
    keys: Vec<Key>,
    desk: [usize; 2],
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, count: usize) -> Option<&'a [u8]> {
        let (now, rest) = self.0.split_at_checked(count)?;
        self.0 = rest;
        Some(now)
    }

    fn word(&mut self) -> Option<[u8; 4]> {
        self.take(4)?.try_into().ok()
    }

    /// Two-byte numbers, all their low bytes first.
    fn pairs(&mut self, count: usize) -> Option<impl Iterator<Item = u16> + use<'a>> {
        let (low, high) = (self.take(count)?, self.take(count)?);
        Some(low.iter().zip(high).map(|(low, high)| u16::from_le_bytes([*low, *high])))
    }
}

impl Paper {
    fn read(file: &[u8]) -> Option<Self> {
        let mut bytes = Vec::new();
        flate2::read::ZlibDecoder::new(file).read_to_end(&mut bytes).ok()?;
        let mut from = Reader(&bytes);
        let mut count = || from.word().map(|word| u32::from_le_bytes(word) as usize);
        let (points, drawn, faces, poses, keys, desk) = (count()?, count()?, count()?, count()?, count()?, [count()?, count()?]);
        let corners: Vec<u16> = from.pairs(drawn)?.collect();
        let faces: Vec<u16> = from.pairs(faces * 3)?.collect();
        let faces = faces.as_chunks::<3>().0.to_vec();
        let mut whole: Vec<Vec<i16>> = Vec::with_capacity(poses);
        for at in 0..poses {
            let mut pose: Vec<i16> =
                from.pairs(points * 3)?.map(|v| (v >> 1) as i16 ^ -((v & 1) as i16)).collect();
            for (j, value) in pose.iter_mut().enumerate() {
                if at > 0 {
                    *value = value.wrapping_add(whole[at - 1][j]);
                }
            }
            whole.push(pose);
        }
        let poses = whole
            .iter()
            .map(|pose| (0..points).map(|i| std::array::from_fn(|axis| f32::from(pose[axis * points + i]) / 8192.0)).collect())
            .collect();
        let mut read: Vec<Key> = Vec::with_capacity(keys);
        for _ in 0..keys {
            let mut value = || from.word().map(f32::from_le_bytes);
            let (time, pose) = (value()?, value()? as usize);
            let turn = [value()?, value()?, value()?, value()?];
            let place = [value()?, value()?, value()?];
            let (mut light, mut dark) =
                read.last().map_or_else(|| (vec![[0; 4]; drawn], vec![0; desk[0] * desk[1]]), |key| (key.light.clone(), key.desk.clone()));
            for side in 0..4 {
                for (light, change) in light.iter_mut().zip(from.take(drawn)?) {
                    light[side] = light[side].wrapping_add(*change);
                }
            }
            for (dark, change) in dark.iter_mut().zip(from.take(desk[0] * desk[1])?) {
                *dark = dark.wrapping_add(*change);
            }
            read.push(Key { time, pose, turn, place, light, desk: dark });
        }
        Some(Self { corners, faces, poses, keys: read, desk })
    }

    /// The corners as they are held at a moment, each with its normal and light, and the shade on
    /// the desk.
    fn at(&self, time: f32, points: &mut Vec<Point>, desk: &mut Vec<u8>) {
        let next = self.keys.partition_point(|key| key.time <= time + 1e-3).max(1);
        let key = &self.keys[next - 1];
        let pose = &self.poses[key.pose];
        let [x, y, z, w] = key.turn;
        points.clear();
        points.extend(self.corners.iter().zip(&key.light).map(|(i, light)| {
            let p = pose[usize::from(*i)];
            let q = [x, y, z];
            let twice = cross(q, p).map(|v| v * 2.0);
            let turned = add(add(p, twice.map(|v| v * w)), cross(q, twice));
            Point { at: add(turned, key.place), normal: [0.0; 3], light: light.map(|v| f32::from(v) / 255.0) }
        }));
        for face in &self.faces {
            let [a, b, c] = face.map(usize::from);
            let normal = cross(sub(points[b].at, points[a].at), sub(points[c].at, points[a].at));
            for i in [a, b, c] {
                points[i].normal = add(points[i].normal, normal);
            }
        }
        desk.clear();
        desk.extend(&key.desk);
    }
}

struct Point {
    at: V3,
    normal: V3,
    light: [f32; 4],
}

const POINT: u64 = 40;

fn bytes(values: impl IntoIterator<Item = f32>) -> Vec<u8> {
    values.into_iter().flat_map(f32::to_le_bytes).collect()
}

fn smooth(from: f64, to: f64, at: f64) -> f32 {
    let t = ((at - from) / (to - from)).clamp(0.0, 1.0);
    (t * t * (3.0 - 2.0 * t)) as f32
}

/// How fast the paper moves, and how many poses it shows each second.
#[derive(Clone, Copy)]
pub struct Pace {
    speed: f64,
    poses: f64,
}

const CALM: Pace = Pace { speed: 1.0, poses: POSES };
// The faster the paper, the more poses a second, so there are still enough of them to see.
/// Opening the app, after the first launch.
pub const OPEN: Pace = Pace { speed: 3.0, poses: 18.0 };
/// Quitting the app.
pub const QUIT: Pace = Pace { speed: 2.0, poses: 15.0 };
/// Moving a note to Trash.
pub const TRASH: Pace = Pace { speed: 1.6, poses: 14.0 };

impl Pace {
    /// How long a part of the motion takes at this pace.
    pub const fn seconds(self, part: f64) -> f64 {
        part / self.speed
    }

    /// How far along the paper is when the pose of a moment began, and how far one pose goes.
    fn held(self, at: f64) -> (f64, f64) {
        let step = self.speed / self.poses;
        ((at.max(0.0) * self.poses + 1e-6).floor() * step, step)
    }
}

/// How the paper looks at one moment.
#[derive(Clone, Copy, PartialEq)]
struct Moment {
    /// Where in the recorded opening it is.
    time: f64,
    /// Its size, from nothing to the whole slot.
    size: f64,
    /// How much of it shows over what lies there instead.
    shown: f32,
    /// How much of its creases shows.
    creased: f32,
    /// How much of the writing is where the window has it, instead of moving with the paper.
    settled: f32,
    /// Only the creases, over what lies there.
    bare: bool,
}

impl Moment {
    /// The welcome, some seconds after the ball appeared.
    fn opening(at: f64, pace: Pace) -> Self {
        let (held, step) = pace.held(at);
        let at = at * pace.speed;
        // It grows for as long as it opens, and reaches the window's size with its last pose.
        let grown = ((held + step) / FLAT).min(1.0);
        let time = GIVES + (RECORDED - GIVES) * (held / FLAT).min(1.0);
        Self {
            time,
            size: 1.0 - (1.0 - grown).powf(1.5),
            shown: 1.0 - smooth(FLAT, FLAT + SMOOTH, at),
            creased: 1.0,
            settled: smooth(SETTLES[0], SETTLES[1], time),
            bare: false,
        }
    }

    /// A deleted page, some seconds after the hand closed on it.
    fn crumpling(at: f64, pace: Pace) -> Self {
        let (held, step) = pace.held(at);
        // The first pose is already creased, so the hand is felt at once. It gets smaller for as
        // long as it is folded, down to a speck.
        let done = ((held + step) / CRUMPLED).min(1.0);
        Self {
            time: RECORDED - (RECORDED - BALL) * done,
            size: 1.0 - (1.0 - SPECK) * done.powf(1.3),
            shown: 1.0,
            creased: 1.0,
            settled: 0.0,
            bare: false,
        }
    }
}

/// Everything made on one graphics device.
struct Engine {
    paper: &'static Paper,
    points: wgpu::Buffer,
    rest: wgpu::Buffer,
    corners: wgpu::Buffer,
    values: wgpu::Buffer,
    desk: wgpu::Texture,
    group: wgpu::BindGroup,
    sheet: wgpu::RenderPipeline,
    shade: wgpu::RenderPipeline,
    paint_module: wgpu::ShaderModule,
    paint_layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    paint: HashMap<(wgpu::TextureFormat, bool), wgpu::RenderPipeline>,
    canvas: Option<Canvas>,
    /// Blank paper, and the page that is being crumpled.
    blank: wgpu::BindGroup,
    page: Option<Page>,
    drawn: (Vec<Point>, Vec<u8>),
    /// What the canvas holds, so a held pose is drawn once.
    held: Option<(Moment, [f32; 4])>,
}

struct Canvas {
    size: [u32; 2],
    samples: wgpu::TextureView,
    depth: wgpu::TextureView,
    image: wgpu::TextureView,
    group: wgpu::BindGroup,
}

struct Page {
    group: wgpu::BindGroup,
    encoded: bool,
}

fn texture_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: true },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    }
}

fn sampler_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
        count: None,
    }
}

impl Engine {
    fn picture(&self, device: &wgpu::Device, image: &wgpu::TextureView) -> wgpu::BindGroup {
        picture(device, &self.paint_layout, &self.sampler, image)
    }

    /// Keep a picture of the page before it is crumpled.
    fn catch_page(&mut self, f: &mut Frame<'_, State>, key: &str, scale: f32) -> Option<()> {
        let paint = f.paint_subtree_at_scale(key, scale).ok()?;
        let format = if paint.srgb_blend { wgpu::TextureFormat::Rgba8Unorm } else { wgpu::TextureFormat::Rgba8UnormSrgb };
        let view = image(f.device, [paint.size.0, paint.size.1], 1, format, wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING);
        let all = paint.instance_range();
        f.draw_scaled_range_with(&paint, &view, format, wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT), all, &mut |_, _| {});
        self.held = None;
        self.page = Some(Page { group: self.picture(f.device, &view), encoded: paint.srgb_blend });
        Some(())
    }

    /// Let go of everything as large as the window.
    fn rest(&mut self) {
        self.canvas = None;
        self.page = None;
    }

    fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Option<Self> {
        use wgpu::{BufferUsages as Use, TextureUsages};
        let paper = PAPER.as_ref()?;
        let buffer = |label, size, usage| {
            device.create_buffer(&wgpu::BufferDescriptor { label: Some(label), size, usage: usage | Use::COPY_DST, mapped_at_creation: false })
        };
        let count = paper.keys[0].light.len();
        let points = buffer("paper points", count as u64 * POINT, Use::VERTEX);
        let rest = buffer("paper fibres", count as u64 * 8, Use::VERTEX);
        let corners = buffer("paper faces", (paper.faces.len() as u64 * 6).next_multiple_of(4), Use::INDEX);
        let values = buffer("paper values", 64, Use::UNIFORM);
        let flat = paper.poses.last()?;
        queue.write_buffer(&rest, 0, &bytes(paper.corners.iter().flat_map(|i| [flat[usize::from(*i)][0], flat[usize::from(*i)][1]])));
        let mut faces: Vec<u8> = paper.faces.iter().flatten().flat_map(|i| i.to_le_bytes()).collect();
        faces.resize(faces.len().next_multiple_of(4), 0);
        queue.write_buffer(&corners, 0, &faces);
        let desk = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("paper shade"),
            size: extent([paper.desk[0] as u32, paper.desk[1] as u32]),
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::R8Unorm,
            usage: TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("paper"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None },
                    count: None,
                },
                texture_entry(1),
                sampler_entry(2),
            ],
        });
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("paper"),
            layout: &layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: values.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&desk.create_view(&Default::default())) },
                wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::Sampler(&sampler) },
            ],
        });
        let module = |label, source: &str| {
            device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some(label), source: wgpu::ShaderSource::Wgsl(source.to_string().into()) })
        };
        let sheet_module = module("paper sheet", SHEET_WGSL);
        let paint_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("paper paint"),
            entries: &[texture_entry(0), sampler_entry(1)],
        });
        let place = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("paper"),
            bind_group_layouts: &[Some(&layout), Some(&paint_layout)],
            immediate_size: 0,
        });
        let point = wgpu::VertexBufferLayout {
            array_stride: POINT,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x3, 2 => Float32x4],
        };
        let fibre = wgpu::VertexBufferLayout {
            array_stride: 8,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &wgpu::vertex_attr_array![3 => Float32x2],
        };
        let pipeline = |entries: [&str; 2], buffers: &[Option<wgpu::VertexBufferLayout<'_>>], paper: bool| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(entries[0]),
                layout: Some(&place),
                vertex: wgpu::VertexState { module: &sheet_module, entry_point: Some(entries[0]), compilation_options: Default::default(), buffers },
                fragment: Some(wgpu::FragmentState {
                    module: &sheet_module,
                    entry_point: Some(entries[1]),
                    compilation_options: Default::default(),
                    targets: &[Some(TARGET.into())],
                }),
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: DEPTH,
                    depth_write_enabled: Some(paper),
                    depth_compare: Some(if paper { wgpu::CompareFunction::Less } else { wgpu::CompareFunction::Always }),
                    stencil: Default::default(),
                    bias: Default::default(),
                }),
                multisample: wgpu::MultisampleState { count: SAMPLES, ..Default::default() },
                multiview_mask: None,
                cache: None,
            })
        };
        let paint_module = module("paper paint", PAINT_WGSL);
        // On a first launch each of these takes a while, so they are made side by side. The last
        // two are what a window draws into, ahead of the first frame.
        let targets = [(wgpu::TextureFormat::Bgra8Unorm, true), (wgpu::TextureFormat::Bgra8UnormSrgb, false)];
        let (sheet, shade, paint) = std::thread::scope(|all| {
            let sheet = all.spawn(|| pipeline(["sheet_vs", "sheet_fs"], &[Some(point), Some(fibre)], true));
            let shade = all.spawn(|| pipeline(["shade_vs", "shade_fs"], &[], false));
            let paint = targets.map(|to| {
                let (module, layout) = (&paint_module, &paint_layout);
                all.spawn(move || (to, paint_pipeline(device, module, layout, to)))
            });
            Some((sheet.join().ok()?, shade.join().ok()?, paint.into_iter().filter_map(|made| made.join().ok()).collect()))
        })?;
        let blank = image(device, [1, 1], 1, TARGET, TextureUsages::TEXTURE_BINDING);
        Some(Self {
            paper,
            points,
            rest,
            corners,
            values,
            desk,
            group,
            sheet,
            shade,
            paint_module,
            blank: picture(device, &paint_layout, &sampler, &blank),
            page: None,
            paint_layout,
            sampler,
            paint,
            canvas: None,
            drawn: Default::default(),
            held: None,
        })
    }

    fn paint_for(&mut self, device: &wgpu::Device, format: wgpu::TextureFormat, encoded: bool) {
        let (module, layout) = (&self.paint_module, &self.paint_layout);
        self.paint.entry((format, encoded)).or_insert_with(|| paint_pipeline(device, module, layout, (format, encoded)));
    }

    fn canvas_for(&mut self, device: &wgpu::Device, size: [u32; 2]) {
        if self.canvas.as_ref().is_some_and(|canvas| canvas.size == size) {
            return;
        }
        let draws = wgpu::TextureUsages::RENDER_ATTACHMENT;
        self.held = None;
        let shown = image(device, size, 1, TARGET, draws | wgpu::TextureUsages::TEXTURE_BINDING);
        self.canvas = Some(Canvas {
            size,
            samples: image(device, size, SAMPLES, TARGET, draws),
            depth: image(device, size, SAMPLES, DEPTH, draws),
            group: self.picture(device, &shown),
            image: shown,
        });
    }

    /// Draw the sheet as it is at a moment, into the canvas.
    fn draw(&mut self, f: &mut Frame<'_, State>, size: [u32; 2], moment: &Moment, color: [f32; 4]) {
        self.canvas_for(f.device, size);
        if self.held == Some((*moment, color)) {
            return;
        }
        self.held = Some((*moment, color));
        let (mut points, mut desk) = std::mem::take(&mut self.drawn);
        self.paper.at(moment.time as f32, &mut points, &mut desk);
        let data = bytes(points.iter().flat_map(|p| p.at.into_iter().chain(p.normal).chain(p.light)));
        f.write_buffer(&self.points, 0, &data);
        // The sheet covers the window whatever its shape, and comes a little closer as it opens,
        // so no edge shows once it is flat.
        let wide = size[0] as f32 / size[1] as f32;
        let whole = (wide / HALF).max(1.0);
        let closer = |near: f32| whole * (1.0 + 0.07 * near);
        let cover = closer(smooth(RECORDED - 1.4, RECORDED, moment.time)) * (moment.size as f32).max(0.001);
        let [r, g, b, _] = color;
        // On a dark desk the paper catches more light until it lies flat, or its folds would be lost.
        let dark = 0.2126 * r + 0.7152 * g + 0.0722 * b < 0.2;
        let lamp = if dark { 1.0 + 1.6 * (1.0 - smooth(RECORDED - 0.6, RECORDED, moment.time)) } else { 1.0 };
        let written = self.page.as_ref().map_or(0.0, |page| if page.encoded { 2.0 } else { 1.0 });
        let values = [r, g, b, moment.creased, cover / wide, cover, moment.shown, written, closer(1.0) / wide, closer(1.0), lamp, 0.0, moment.settled, (moment.size as f32).max(0.001), f32::from(u8::from(moment.bare)), 0.0];
        f.write_buffer(&self.values, 0, &bytes(values));
        f.queue.write_texture(
            wgpu::TexelCopyTextureInfo { texture: &self.desk, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
            &desk,
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(self.paper.desk[0] as u32), rows_per_image: None },
            extent([self.paper.desk[0] as u32, self.paper.desk[1] as u32]),
        );
        self.drawn = (points, desk);
        let Some(canvas) = &self.canvas else { return };
        let mut pass = f.encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("paper"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &canvas.samples,
                depth_slice: None,
                resolve_target: Some(&canvas.image),
                ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT), store: wgpu::StoreOp::Discard },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &canvas.depth,
                depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Clear(1.0), store: wgpu::StoreOp::Discard }),
                stencil_ops: None,
            }),
            ..Default::default()
        });
        pass.set_bind_group(0, &self.group, &[]);
        pass.set_bind_group(1, self.page.as_ref().map_or(&self.blank, |page| &page.group), &[]);
        pass.set_pipeline(&self.shade);
        pass.draw(0..3, 0..1);
        pass.set_pipeline(&self.sheet);
        pass.set_vertex_buffer(0, self.points.slice(..));
        pass.set_vertex_buffer(1, self.rest.slice(..));
        pass.set_index_buffer(self.corners.slice(..), wgpu::IndexFormat::Uint16);
        pass.draw_indexed(0..self.paper.faces.len() as u32 * 3, 0, 0..1);
    }
}

fn paint_pipeline(
    device: &wgpu::Device,
    module: &wgpu::ShaderModule,
    layout: &wgpu::BindGroupLayout,
    (format, encoded): (wgpu::TextureFormat, bool),
) -> wgpu::RenderPipeline {
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("paper paint"),
        bind_group_layouts: &[Some(layout)],
        immediate_size: 0,
    });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("paper paint"),
        layout: Some(&layout),
        vertex: wgpu::VertexState { module, entry_point: Some("paint_vs"), compilation_options: Default::default(), buffers: &[] },
        fragment: Some(wgpu::FragmentState {
            module,
            entry_point: Some(if encoded { "paint_encoded_fs" } else { "paint_linear_fs" }),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format,
                blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: None,
        multisample: Default::default(),
        multiview_mask: None,
        cache: None,
    })
}

fn extent(size: [u32; 2]) -> wgpu::Extent3d {
    wgpu::Extent3d { width: size[0], height: size[1], depth_or_array_layers: 1 }
}

fn image(device: &wgpu::Device, size: [u32; 2], sample_count: u32, format: wgpu::TextureFormat, usage: wgpu::TextureUsages) -> wgpu::TextureView {
    device
        .create_texture(&wgpu::TextureDescriptor {
            label: Some("paper picture"),
            size: extent(size),
            mip_level_count: 1,
            sample_count,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage,
            view_formats: &[],
        })
        .create_view(&Default::default())
}

fn picture(device: &wgpu::Device, layout: &wgpu::BindGroupLayout, sampler: &wgpu::Sampler, image: &wgpu::TextureView) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("paper picture"),
        layout,
        entries: &[
            wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(image) },
            wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(sampler) },
        ],
    })
}

/// Paints the paper at its slot while there is one. Rune draws everything else. What it needs is
/// made once, on a thread of its own, so it is there before the first note is deleted.
#[derive(Default)]
pub struct Stage {
    /// The window opens with the paper, so it has to wait for the graphics card.
    opens: bool,
    key: Option<DeviceKey>,
    /// Where the worker leaves what it made.
    built: Arc<Mutex<Option<Engine>>>,
    engine: Option<Engine>,
    moving: bool,
    drew: bool,
}

impl Stage {
    pub fn opening() -> Self {
        Self { opens: true, ..Self::default() }
    }
}

/// Whether the sheet has nothing left to show.
pub fn is_over(time: f64) -> bool {
    time >= FLAT + SMOOTH
}

impl Stage {
    /// The whole window as a sheet of paper, while the app opens or quits.
    fn door(&mut self, f: &mut Frame<'_, State>, sheet: Sheet) {
        self.moving = true;
        self.drew = true;
        let Some(engine) = self.engine.as_mut() else {
            return if sheet == (Sheet::Waiting { leaving: true }) { f.draw_ui() } else { wipe(f) };
        };
        let scale = f.rt.env().scale;
        let (moment, under) = match sheet {
            Sheet::Waiting { leaving } => {
                engine.page = None;
                if !leaving || engine.catch_page(f, WINDOW, scale).is_some() {
                    f.rt.state.door.paper_is_ready();
                }
                return if leaving { f.draw_ui() } else { wipe(f) };
            }
            Sheet::Opening(at) => {
                let flat = at >= OPEN.seconds(FLAT);
                // Once it is flat the window itself is there, and only creases are left to go.
                let moment = Moment { bare: flat, ..Moment::opening(at, OPEN) };
                // The window goes on living on the paper: each pose carries it as it is by then.
                if !flat && engine.held.is_none_or(|(held, _)| held != moment) {
                    engine.catch_page(f, WINDOW, scale);
                }
                (moment, flat)
            }
            Sheet::Crumpling(at) => (Moment::crumpling(at, QUIT), false),
        };
        let (size, color) = ([f.size.0.max(1), f.size.1.max(1)], f.rt.state.door.paper());
        engine.draw(f, size, &moment, color);
        if under {
            f.draw_ui();
        }
        let to = (f.format, f.srgb_blend());
        engine.paint_for(f.device, to.0, to.1);
        if let (Some(canvas), Some(paint)) = (&engine.canvas, engine.paint.get(&to)) {
            let load = if under { wgpu::LoadOp::Load } else { wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT) };
            cover(f, load, Some((paint, &canvas.group)));
        }
    }
}

/// Nothing at all in the window.
fn wipe(f: &mut Frame<'_, State>) {
    cover(f, wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT), None);
}

/// Draw a picture over the whole window.
fn cover(f: &mut Frame<'_, State>, load: wgpu::LoadOp<wgpu::Color>, picture: Option<(&wgpu::RenderPipeline, &wgpu::BindGroup)>) {
    let mut pass = f.encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("paper window"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: f.target,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations { load, store: wgpu::StoreOp::Store },
        })],
        ..Default::default()
    });
    if let Some((paint, picture)) = picture {
        pass.set_pipeline(paint);
        pass.set_bind_group(0, picture, &[]);
        pass.draw(0..3, 0..1);
    }
}

impl Compositor<State> for Stage {
    fn render(&mut self, f: &mut Frame<'_, State>) {
        (self.moving, self.drew) = (false, false);
        if self.key != Some(f.device_key()) {
            self.release_gpu();
            self.key = Some(f.device_key());
            match f.gpu_handle() {
                Some(gpu) if !rune::is_headless() => {
                    let built = Arc::clone(&self.built);
                    std::thread::spawn(move || {
                        let engine = gpu.with(Engine::new).flatten();
                        if !gpu.is_lost() {
                            *built.lock().unwrap() = engine;
                        }
                    });
                }
                _ => self.engine = Engine::new(f.device, f.queue),
            }
        }
        if let Some(engine) = self.built.lock().unwrap().take() {
            self.engine = Some(engine);
        }
        if let Some(sheet) = f.rt.state.door.sheet(f.rt.clock()) {
            return self.door(f, sheet);
        }
        let slot = f.effect_slot(SLOT);
        let Some(engine) = self.engine.as_mut() else {
            // Nothing else asks for a frame while the paper is being made, and it is wanted now.
            self.moving = slot.is_some();
            return f.draw_ui();
        };
        let Some(slot) = slot else {
            engine.rest();
            return f.draw_ui();
        };
        let (rect, scale, color) = (slot.rect, slot.scale, slot.data);
        // The clock the motion is started on. Animation time falls behind it whenever the window rests.
        let now = f.rt.clock();
        self.moving = true;
        let moment = if f.rt.state.paper_motion.is_crumpling() {
            if engine.page.is_none() {
                if engine.catch_page(f, crate::paper_motion::PAGE, scale).is_none() {
                    return f.draw_ui();
                }
                f.rt.state.paper_motion.page_is_caught();
            }
            let Some(at) = f.rt.state.paper_motion.crumpled_for(now) else { return f.draw_ui() };
            self.moving = at < TRASH.seconds(CRUMPLED);
            Moment::crumpling(at, TRASH)
        } else {
            engine.page = None;
            f.rt.state.first_page.paper_is_ready();
            let Some(at) = f.rt.state.first_page.paper_time(now) else { return f.draw_ui() };
            self.moving = !is_over(at);
            Moment::opening(at, CALM)
        };
        self.drew = true;
        let size = [rect[2].round().max(1.0) as u32, rect[3].round().max(1.0) as u32];
        engine.draw(f, size, &moment, color);
        let (device, clear) = (f.device, f.rt.clear_color());
        f.prepare_ui();
        f.ui.draw_with(f.encoder, f.target, clear, &mut |pass, site| {
            if site.mark != SLOT {
                return;
            }
            let (x, y) = (rect[0] - site.origin[0], rect[1] - site.origin[1]);
            engine.paint_for(device, site.format, site.srgb_blend);
            let (Some(canvas), Some(paint)) = (&engine.canvas, engine.paint.get(&(site.format, site.srgb_blend))) else { return };
            pass.set_viewport(x, y, rect[2].min(site.size[0] as f32 - x), rect[3].min(site.size[1] as f32 - y), 0.0, 1.0);
            pass.set_pipeline(paint);
            pass.set_bind_group(0, &canvas.group, &[]);
            pass.draw(0..3, 0..1);
            pass.set_viewport(0.0, 0.0, site.size[0] as f32, site.size[1] as f32, 0.0, 1.0);
        });
    }

    fn supports_cpu(&self) -> bool {
        !self.opens
    }

    fn release_gpu(&mut self) {
        self.engine = None;
        self.key = None;
        // A worker still building leaves its engine where nobody looks.
        self.built = Arc::default();
    }

    fn animating(&self) -> bool {
        self.moving
    }

    fn draws_own(&self) -> bool {
        self.drew
    }
}

const SHEET_WGSL: &str = r#"
struct Values {
    // Its colour, and how much of its creases shows.
    paper: vec4<f32>,
    // Across, up, how much of the paper shows, and whether there is writing on it: 2 if the
    // picture of the page still has to be decoded.
    view: vec4<f32>,
    // How far the flat sheet reaches past the page, across and up; and how much brighter the lamp is.
    page: vec4<f32>,
    // How much of the writing is where the window has it, how large the sheet is, and whether
    // only its creases are drawn.
    rest: vec4<f32>,
}
@group(0) @binding(0) var<uniform> values: Values;
@group(0) @binding(1) var desk: texture_2d<f32>;
@group(0) @binding(2) var soft: sampler;
@group(1) @binding(0) var written: texture_2d<f32>;
@group(1) @binding(1) var fine: sampler;

const EYE: f32 = 4.4;
const LAMP: vec3<f32> = vec3<f32>(-0.5009, 0.5811, 0.6412);

struct Shown {
    @builtin(position) position: vec4<f32>,
    @location(0) place: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) light: vec4<f32>,
    @location(3) fibre: vec2<f32>,
    @location(4) window: vec2<f32>,
}

@vertex
fn sheet_vs(@location(0) place: vec3<f32>, @location(1) normal: vec3<f32>, @location(2) light: vec4<f32>, @location(3) fibre: vec2<f32>) -> Shown {
    let near = EYE / (EYE - place.z);
    var out: Shown;
    out.position = vec4<f32>(place.xy * near * values.view.xy, clamp(0.85 - place.z * 0.4, 0.0, 1.0), 1.0);
    out.place = place;
    out.normal = normalize(normal + vec3<f32>(0.0, 0.0, 1e-9));
    out.light = light;
    out.fibre = fibre;
    out.window = out.position.xy / values.rest.y;
    return out;
}

fn dust(at: vec2<f32>) -> f32 {
    let cell = fract(at * vec2<f32>(0.1031, 0.1030));
    let mixed = cell.x + cell.y * 7.13 + dot(cell, cell.yx + 33.33);
    return fract(sin(mixed * 43.7585) * 4375.85);
}

fn cloud(at: vec2<f32>) -> f32 {
    let cell = floor(at);
    let part = fract(at);
    let ease = part * part * (3.0 - 2.0 * part);
    let low = mix(dust(cell), dust(cell + vec2<f32>(1.0, 0.0)), ease.x);
    let high = mix(dust(cell + vec2<f32>(0.0, 1.0)), dust(cell + vec2<f32>(1.0, 1.0)), ease.x);
    return mix(low, high, ease.y);
}

// The page's writing on one side of the sheet; from behind only a trace of it shows through.
fn sheet_color(fibre: vec2<f32>, window: vec2<f32>, front: bool) -> vec3<f32> {
    let at = mix(fibre * values.page.xy, window, values.rest.x) * vec2<f32>(0.5, -0.5) + 0.5;
    let got = textureSample(written, fine, at).rgb;
    let low = got / 12.92;
    let high = pow((got + 0.055) / 1.055, vec3<f32>(2.4));
    let ink = select(got, select(high, low, got <= vec3<f32>(0.04045)), values.view.w > 1.5);
    let past = max(abs(at.x - 0.5), abs(at.y - 0.5)) > 0.5;
    let seen = select(select(0.12, 1.0, front), 0.0, past || values.view.w < 0.5);
    return mix(values.paper.rgb, ink, seen);
}

@fragment
fn sheet_fs(in: Shown, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> {
    var normal = normalize(in.normal);
    // Its fibres, too small to see one by one.
    let tooth = vec2<f32>(cloud(in.fibre * 310.0) - 0.5, cloud(in.fibre * 310.0 + 71.7) - 0.5);
    normal = normalize(normal + vec3<f32>(tooth * 0.02, 0.0));
    let side = select(-1.0, 1.0, front);
    normal = normal * side;
    let own = select(in.light.zw, in.light.xy, front);
    let other = select(in.light.xy, in.light.zw, front);
    let faces_lamp = dot(normal, LAMP) / LAMP.z;
    let direct = own.x * max(faces_lamp, 0.0);
    // Light behind a single layer glows through it.
    let through = other.x * max(-faces_lamp, 0.0) * 0.24;
    let sky = own.y * 1.25;
    var shade = 0.50 * direct + 0.50 * sky + 0.5 * through;
    // Above the flat sheet's brightness it only leans towards white.
    shade = select(shade, 1.0 + (shade - 1.0) / (1.0 + (shade - 1.0) * 6.0), shade > 1.0);
    // What light is left between folds has been thrown from paper to paper, and warmed.
    let warm = pow(vec3<f32>(max(shade, 0.0)), vec3<f32>(1.0, 1.05, 1.13));
    let light = mix(vec3<f32>(1.0), warm, values.paper.w) * values.page.z;
    let left = values.view.z;
    if (values.rest.z > 0.5) {
        // The window's own writing stays as it is under the shade of the creases.
        let kept = clamp(light.g, 0.0, 1.0);
        let dark = 1.0 - select(kept, pow(kept, 1.0 / 2.2), values.view.w > 1.5);
        return vec4<f32>(0.0, 0.0, 0.0, dark * left);
    }
    return vec4<f32>(min(sheet_color(in.fibre, in.window, front) * light, vec3<f32>(1.0)), 1.0) * left;
}

struct Shade {
    @builtin(position) position: vec4<f32>,
    @location(0) at: vec2<f32>,
}

@vertex
fn shade_vs(@builtin(vertex_index) i: u32) -> Shade {
    let corner = vec2<f32>(f32(i & 1u) * 4.0 - 1.0, f32(i >> 1u) * 4.0 - 1.0);
    var out: Shade;
    out.position = vec4<f32>(corner, 0.99, 1.0);
    out.at = vec2<f32>(corner.x / values.view.x / 1.512, -corner.y / values.view.y) * 0.5 + 0.5;
    return out;
}

@fragment
fn shade_fs(in: Shade) -> @location(0) vec4<f32> {
    let dark = textureSample(desk, soft, in.at).r;
    return vec4<f32>(0.0, 0.0, 0.0, clamp(dark * 0.44, 0.0, 1.0) * values.view.z);
}
"#;

const PAINT_WGSL: &str = r#"
@group(0) @binding(0) var image: texture_2d<f32>;
@group(0) @binding(1) var soft: sampler;

struct Painted {
    @builtin(position) position: vec4<f32>,
    @location(0) at: vec2<f32>,
}

@vertex
fn paint_vs(@builtin(vertex_index) i: u32) -> Painted {
    let corner = vec2<f32>(f32(i & 1u) * 2.0, f32(i >> 1u) * 2.0);
    var out: Painted;
    out.position = vec4<f32>(corner.x * 2.0 - 1.0, 1.0 - corner.y * 2.0, 0.0, 1.0);
    out.at = corner;
    return out;
}

@fragment
fn paint_linear_fs(in: Painted) -> @location(0) vec4<f32> {
    return textureSample(image, soft, in.at);
}

@fragment
fn paint_encoded_fs(in: Painted) -> @location(0) vec4<f32> {
    let got = textureSample(image, soft, in.at);
    let color = got.rgb / max(got.a, 1e-4);
    let low = color * 12.92;
    let high = 1.055 * pow(max(color, vec3<f32>(1e-6)), vec3<f32>(1.0 / 2.4)) - 0.055;
    return vec4<f32>(select(high, low, color <= vec3<f32>(0.0031308)) * got.a, got.a);
}
"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_recorded_sheet_opens_from_a_ball_to_the_whole_window() {
        let paper = PAPER.as_ref().unwrap();
        let (mut points, mut desk) = (Vec::new(), Vec::new());
        let mut reach = |time: f32| {
            paper.at(time, &mut points, &mut desk);
            assert!(points.iter().all(|p| p.at.iter().chain(&p.normal).all(|v| v.is_finite())));
            points.iter().fold([0.0f32; 3], |most, p| std::array::from_fn(|i| most[i].max(p.at[i].abs())))
        };
        let ball = reach(0.1);
        assert!(ball[0] < 0.45 && ball[1] < 0.45, "{ball:?}");
        let flat = reach(RECORDED as f32);
        assert!((flat[0] - HALF).abs() < 0.04 && (flat[1] - 1.0).abs() < 0.03 && flat[2] < 0.1, "{flat:?}");
        assert!(paper.faces.iter().flatten().all(|i| usize::from(*i) < points.len()));
        assert!((f64::from(paper.keys.last().unwrap().time) - RECORDED).abs() < 0.05);
    }

    #[test]
    fn a_deleted_page_gets_smaller_with_every_fold() {
        let first = Moment::crumpling(0.0, CALM);
        assert!(first.size > 0.9 && first.time > RECORDED / 2.0, "the first pose is still a sheet");
        assert!((Moment::crumpling(CRUMPLED, CALM).size - SPECK).abs() < 1e-9);
        let mut last = first;
        for frame in 1..60 {
            let now = Moment::crumpling(f64::from(frame) * CRUMPLED / 60.0, CALM);
            assert!(now.time <= last.time && now.size <= last.size && now.shown == 1.0);
            last = now;
        }
        assert!((last.time - BALL).abs() < 1e-6);
    }

    /// Each pose is folded less and larger than the one before, and the last one is the window.
    #[test]
    fn the_paper_grows_for_as_long_as_it_opens() {
        for pace in [CALM, OPEN] {
            let end = pace.seconds(FLAT);
            let poses: Vec<_> = (0..(end * pace.poses - 1e-6).ceil() as usize).map(|i| Moment::opening((i as f64 + 0.01) / pace.poses, pace)).collect();
            assert!(poses[0].size < 0.25);
            assert!(poses.windows(2).all(|pair| pair[0].size <= pair[1].size && pair[0].time < pair[1].time));
            let last = poses.last().unwrap();
            assert!(last.size == 1.0 && last.settled == 1.0 && last.shown == 1.0);
        }
    }

    /// It moves like stop motion: a pose stands still until the next one.
    #[test]
    fn every_pose_is_held() {
        for look in [Moment::opening, Moment::crumpling] {
            let poses = |from: f64| (0..6).map(|i| look(from + 0.001 + f64::from(i) * 0.016, CALM)).map(|m| (m.time, m.size)).collect::<Vec<_>>();
            assert!(poses(0.2).windows(2).all(|pair| pair[0] == pair[1]));
            assert_ne!(poses(0.2)[0], poses(0.3)[0]);
        }
    }

    /// Metal refuses a value named after the function it comes from; the other systems allow it.
    #[test]
    fn no_shader_value_is_named_after_its_function() {
        for source in [
            include_str!("paper_motion.rs"),
            include_str!("paper_sheet.rs"),
            include_str!("first_page.rs"),
            include_str!("finished.rs"),
            include_str!("shaders.rs"),
            include_str!("ink.rs"),
        ] {
            for shader in source.split("_WGSL: &str = r#\"").skip(1).filter_map(|rest| rest.split("\"#;").next()) {
                for line in shader.lines() {
                    let Some((name, value)) = line.trim().strip_prefix("let ").and_then(|l| l.split_once(" = ")) else {
                        continue;
                    };
                    let calls_itself = value
                        .match_indices(&format!("{name}("))
                        .any(|(at, _)| !value[..at].ends_with(|c: char| c.is_alphanumeric() || c == '_'));
                    assert!(!calls_itself, "{line}");
                }
            }
        }
    }
}
