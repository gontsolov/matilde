//! The sheet Matilde opens with: a ball of real paper that grows from the middle of the window and
//! opens until it lies flat.
//!
//! The paper was crumpled and opened in a simulation, and its light was traced, by
//! tools/paper; assets/paper.bin holds the key frames. This draws the sheet between them, as
//! triangles with depth, at the effect slot the welcome puts behind its words.

use std::collections::HashMap;
use std::io::Read;
use std::sync::{Arc, Mutex};

use rune::compose::{Compositor, DeviceKey, Frame};
use rune::wgpu;

use crate::model::State;

/// The welcome's effect slot. Its data is the paper's colour.
pub const SLOT: u32 = 1;

/// When the sheet lies flat over the whole window, in seconds from the start.
pub const FLAT: f64 = 2.1;
/// How long the ball takes to reach its size.
const GROW: f64 = 0.36;
/// The last creases ease out while the name is written.
const SMOOTH: f64 = 2.6;

/// Half the sheet's width; its half height is 1.
const HALF: f32 = 1.512;
const SAMPLES: u32 = 4;
const TARGET: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;
const DEPTH: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;

static PAPER: &[u8] = include_bytes!("../assets/paper.bin");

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
    /// Lamp and sky from above, then lamp and sky from below, for every point.
    light: Vec<[u8; 4]>,
    desk: Vec<u8>,
}

/// The recorded opening.
struct Paper {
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
        let (points, faces, poses, keys, desk) = (count()?, count()?, count()?, count()?, [count()?, count()?]);
        let corners: Vec<u16> = from.pairs(faces * 3)?.collect();
        let faces = corners.as_chunks::<3>().0.to_vec();
        let mut whole: Vec<Vec<i16>> = Vec::with_capacity(poses);
        for at in 0..poses {
            let mut pose: Vec<i16> =
                from.pairs(points * 3)?.map(|v| (v >> 1) as i16 ^ -((v & 1) as i16)).collect();
            for (j, value) in pose.iter_mut().enumerate() {
                let guess = match at {
                    0 => 0,
                    1 => whole[0][j],
                    _ => whole[at - 1][j].wrapping_mul(2).wrapping_sub(whole[at - 2][j]),
                };
                *value = value.wrapping_add(guess);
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
                read.last().map_or_else(|| (vec![[0; 4]; points], vec![0; desk[0] * desk[1]]), |key| (key.light.clone(), key.desk.clone()));
            for side in 0..4 {
                for (light, change) in light.iter_mut().zip(from.take(points)?) {
                    light[side] = light[side].wrapping_add(*change);
                }
            }
            for (dark, change) in dark.iter_mut().zip(from.take(desk[0] * desk[1])?) {
                *dark = dark.wrapping_add(*change);
            }
            read.push(Key { time, pose, turn, place, light, desk: dark });
        }
        Some(Self { faces, poses, keys: read, desk })
    }

    /// The points at a moment, each with its normal and light, and the shade on the desk.
    fn at(&self, time: f32, points: &mut Vec<Point>, desk: &mut Vec<u8>) {
        let next = self.keys.partition_point(|key| key.time <= time).clamp(1, self.keys.len() - 1);
        let (a, b) = (&self.keys[next - 1], &self.keys[next]);
        let t = ((time - a.time) / (b.time - a.time)).clamp(0.0, 1.0);
        let mix = |a: f32, b: f32| a + (b - a) * t;
        // Through the poses on either side too, so the paper never changes pace at a key.
        let last = self.poses.len() - 1;
        let around = [a.pose.saturating_sub(1), a.pose, b.pose, (b.pose + 1).min(last)].map(|pose| &self.poses[pose]);
        let (t2, t3) = (t * t, t * t * t);
        let share = if a.pose == b.pose {
            [0.0, 1.0, 0.0, 0.0]
        } else {
            [-0.5 * t3 + t2 - 0.5 * t, 1.5 * t3 - 2.5 * t2 + 1.0, -1.5 * t3 + 2.0 * t2 + 0.5 * t, 0.5 * t3 - 0.5 * t2]
        };
        let near = if (0..4).map(|i| a.turn[i] * b.turn[i]).sum::<f32>() < 0.0 { -1.0 } else { 1.0 };
        let turn: [f32; 4] = std::array::from_fn(|i| mix(a.turn[i], b.turn[i] * near));
        let length = turn.iter().map(|v| v * v).sum::<f32>().sqrt();
        let [x, y, z, w] = turn.map(|v| v / length);
        let place: V3 = std::array::from_fn(|i| mix(a.place[i], b.place[i]));
        points.clear();
        points.extend((0..a.light.len()).map(|i| {
            let p: V3 = std::array::from_fn(|axis| (0..4).map(|k| around[k][i][axis] * share[k]).sum());
            let q = [x, y, z];
            let twice = cross(q, p).map(|v| v * 2.0);
            let turned = add(add(p, twice.map(|v| v * w)), cross(q, twice));
            let light = std::array::from_fn(|k| mix(f32::from(a.light[i][k]), f32::from(b.light[i][k])) / 255.0);
            Point { at: add(turned, place), normal: [0.0; 3], light }
        }));
        for face in &self.faces {
            let [a, b, c] = face.map(usize::from);
            let normal = cross(sub(points[b].at, points[a].at), sub(points[c].at, points[a].at));
            for i in [a, b, c] {
                points[i].normal = add(points[i].normal, normal);
            }
        }
        desk.clear();
        desk.extend(a.desk.iter().zip(&b.desk).map(|(a, b)| mix(f32::from(*a), f32::from(*b)).round() as u8));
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

/// Everything made on one graphics device.
struct Engine {
    paper: Paper,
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
    drawn: (Vec<Point>, Vec<u8>),
}

struct Canvas {
    size: [u32; 2],
    samples: wgpu::TextureView,
    depth: wgpu::TextureView,
    image: wgpu::TextureView,
    group: wgpu::BindGroup,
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
    fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Option<Self> {
        use wgpu::{BufferUsages as Use, TextureUsages};
        let paper = Paper::read(PAPER)?;
        let buffer = |label, size, usage| {
            device.create_buffer(&wgpu::BufferDescriptor { label: Some(label), size, usage: usage | Use::COPY_DST, mapped_at_creation: false })
        };
        let count = paper.keys[0].light.len();
        let points = buffer("paper points", count as u64 * POINT, Use::VERTEX);
        let rest = buffer("paper fibres", count as u64 * 8, Use::VERTEX);
        let corners = buffer("paper faces", paper.faces.len() as u64 * 6, Use::INDEX);
        let values = buffer("paper values", 48, Use::UNIFORM);
        let flat = paper.poses.last()?;
        queue.write_buffer(&rest, 0, &bytes(flat.iter().flat_map(|p| [p[0], p[1]])));
        let faces: Vec<u8> = paper.faces.iter().flatten().flat_map(|i| i.to_le_bytes()).collect();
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
        let place = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("paper"),
            bind_group_layouts: &[Some(&layout)],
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
        let sheet = pipeline(["sheet_vs", "sheet_fs"], &[Some(point), Some(fibre)], true);
        let shade = pipeline(["shade_vs", "shade_fs"], &[], false);
        let paint_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("paper paint"),
            entries: &[texture_entry(0), sampler_entry(1)],
        });
        let mut engine = Self {
            paper,
            points,
            rest,
            corners,
            values,
            desk,
            group,
            sheet,
            shade,
            paint_module: module("paper paint", PAINT_WGSL),
            paint_layout,
            sampler,
            paint: HashMap::new(),
            canvas: None,
            drawn: Default::default(),
        };
        // What a window draws into, ahead of the first frame.
        engine.paint_for(device, wgpu::TextureFormat::Bgra8Unorm, true);
        engine.paint_for(device, wgpu::TextureFormat::Bgra8UnormSrgb, false);
        Some(engine)
    }

    fn paint_for(&mut self, device: &wgpu::Device, format: wgpu::TextureFormat, encoded: bool) -> &wgpu::RenderPipeline {
        let (module, layout) = (&self.paint_module, &self.paint_layout);
        self.paint.entry((format, encoded)).or_insert_with(|| {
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
        })
    }

    fn canvas_for(&mut self, device: &wgpu::Device, size: [u32; 2]) {
        if self.canvas.as_ref().is_some_and(|canvas| canvas.size == size) {
            return;
        }
        let view = |format, sample_count, usage| {
            device
                .create_texture(&wgpu::TextureDescriptor {
                    label: Some("paper canvas"),
                    size: extent(size),
                    mip_level_count: 1,
                    sample_count,
                    dimension: wgpu::TextureDimension::D2,
                    format,
                    usage,
                    view_formats: &[],
                })
                .create_view(&Default::default())
        };
        let draws = wgpu::TextureUsages::RENDER_ATTACHMENT;
        let image = view(TARGET, 1, draws | wgpu::TextureUsages::TEXTURE_BINDING);
        self.canvas = Some(Canvas {
            size,
            samples: view(TARGET, SAMPLES, draws),
            depth: view(DEPTH, SAMPLES, draws),
            group: device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("paper paint"),
                layout: &self.paint_layout,
                entries: &[
                    wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&image) },
                    wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(&self.sampler) },
                ],
            }),
            image,
        });
    }

    /// Draw the sheet as it is at a moment, into the canvas.
    fn draw(&mut self, f: &mut Frame<'_, State>, size: [u32; 2], time: f64, color: [f32; 4]) {
        self.canvas_for(f.device, size);
        let (mut points, mut desk) = std::mem::take(&mut self.drawn);
        self.paper.at(time as f32, &mut points, &mut desk);
        let data = bytes(points.iter().flat_map(|p| p.at.into_iter().chain(p.normal).chain(p.light)));
        f.write_buffer(&self.points, 0, &data);
        // The sheet covers the window whatever its shape, and comes a little closer as it opens,
        // so no edge shows once it is flat.
        let wide = size[0] as f32 / size[1] as f32;
        // Quickly up to its size, slowing as it gets there.
        let grown = 1.0 - (1.0 - (time / GROW).clamp(0.0, 1.0)).powi(3);
        let cover = (wide / HALF).max(1.0) * (grown as f32).max(0.001) * (1.0 + 0.07 * smooth(FLAT - 1.4, FLAT, time));
        let left = 1.0 - smooth(FLAT - 0.2, FLAT + SMOOTH, time);
        let [r, g, b, _] = color;
        let dark = if r + g + b < 1.2 { 1.0 } else { 0.0 };
        f.write_buffer(&self.values, 0, &bytes([r, g, b, 1.0, cover / wide, cover, left, dark, size[1] as f32, 0.0, 0.0, 0.0]));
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
        pass.set_pipeline(&self.shade);
        pass.draw(0..3, 0..1);
        pass.set_pipeline(&self.sheet);
        pass.set_vertex_buffer(0, self.points.slice(..));
        pass.set_vertex_buffer(1, self.rest.slice(..));
        pass.set_index_buffer(self.corners.slice(..), wgpu::IndexFormat::Uint16);
        pass.draw_indexed(0..self.paper.faces.len() as u32 * 3, 0, 0..1);
    }
}

fn extent(size: [u32; 2]) -> wgpu::Extent3d {
    wgpu::Extent3d { width: size[0], height: size[1], depth_or_array_layers: 1 }
}

/// Paints the paper at its slot while the welcome has one. Rune draws everything else.
#[derive(Default)]
pub struct Stage {
    key: Option<DeviceKey>,
    /// Where the worker leaves what it made.
    built: Arc<Mutex<Option<Engine>>>,
    engine: Option<Engine>,
    moving: bool,
}

/// Whether the sheet has nothing left to show.
pub fn is_over(time: f64) -> bool {
    time >= FLAT + SMOOTH
}

impl Compositor<State> for Stage {
    fn render(&mut self, f: &mut Frame<'_, State>) {
        self.moving = false;
        let Some(slot) = f.effect_slot(SLOT) else {
            if self.key.is_some() {
                self.release_gpu();
            }
            return f.draw_ui();
        };
        let (rect, color) = (slot.rect, slot.data);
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
        let Some(engine) = self.engine.as_mut() else { return f.draw_ui() };
        f.rt.state.first_page.paper_is_ready();
        let Some(time) = f.rt.state.first_page.paper_time(f.rt.t) else { return f.draw_ui() };
        self.moving = !is_over(time);
        let size = [rect[2].round().max(1.0) as u32, rect[3].round().max(1.0) as u32];
        engine.draw(f, size, time, color);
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
        self.key.is_some()
    }
}

const SHEET_WGSL: &str = r#"
struct Values {
    paper: vec4<f32>,
    // Across, up, how much of the creases is left, and whether the paper is dark.
    view: vec4<f32>,
    size: vec4<f32>,
}
@group(0) @binding(0) var<uniform> values: Values;
@group(0) @binding(1) var desk: texture_2d<f32>;
@group(0) @binding(2) var soft: sampler;

const EYE: f32 = 4.4;
const LAMP: vec3<f32> = vec3<f32>(-0.5009, 0.5811, 0.6412);

struct Shown {
    @builtin(position) position: vec4<f32>,
    @location(0) place: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) light: vec4<f32>,
    @location(3) fibre: vec2<f32>,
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

@fragment
fn sheet_fs(in: Shown, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> {
    // Paper breaks into small flat faces with soft edges: partly the face, partly the bend.
    var face = cross(dpdx(in.place), dpdy(in.place));
    face = face / max(length(face), 1e-12);
    let bend = normalize(in.normal);
    face = select(-face, face, dot(face, bend) > 0.0);
    var normal = normalize(mix(bend, face, 0.18));
    // Its fibres, too small to see one by one.
    let tooth = vec2<f32>(cloud(in.fibre * 310.0) - 0.5, cloud(in.fibre * 310.0 + 71.7) - 0.5);
    normal = normalize(normal + vec3<f32>(tooth * 0.045, 0.0));
    let side = select(-1.0, 1.0, front);
    normal = normal * side;
    let own = select(in.light.zw, in.light.xy, front);
    let other = select(in.light.xy, in.light.zw, front);
    let faces_lamp = dot(normal, LAMP) / LAMP.z;
    let direct = own.x * max(faces_lamp, 0.0);
    // Light behind a single layer glows through it.
    let through = other.x * max(-faces_lamp, 0.0) * 0.24;
    let sky = own.y * 1.25;
    var shade = 0.56 * direct + 0.44 * sky + 0.5 * through;
    shade = shade * (1.0 + (cloud(in.fibre * 160.0) - 0.5) * 0.022);
    // Above the flat sheet's brightness it only leans towards white.
    shade = select(shade, 1.0 + (shade - 1.0) / (1.0 + (shade - 1.0) * 6.0), shade > 1.0);
    // What light is left between folds has been thrown from paper to paper, and warmed.
    let warm = pow(vec3<f32>(max(shade, 0.0)), vec3<f32>(1.0, 1.05, 1.13));
    let left = values.view.z;
    return vec4<f32>(min(values.paper.rgb * warm, vec3<f32>(1.0)), 1.0) * left;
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
    return vec4<f32>(0.0, 0.0, 0.0, clamp(dark * 0.62, 0.0, 1.0) * values.view.z);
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
        let paper = Paper::read(PAPER).unwrap();
        let (mut points, mut desk) = (Vec::new(), Vec::new());
        let mut reach = |time: f32| {
            paper.at(time, &mut points, &mut desk);
            assert!(points.iter().all(|p| p.at.iter().chain(&p.normal).all(|v| v.is_finite())));
            points.iter().fold([0.0f32; 3], |most, p| std::array::from_fn(|i| most[i].max(p.at[i].abs())))
        };
        let ball = reach(0.1);
        assert!(ball[0] < 0.45 && ball[1] < 0.45, "{ball:?}");
        let flat = reach(FLAT as f32);
        assert!((flat[0] - HALF).abs() < 0.04 && (flat[1] - 1.0).abs() < 0.03 && flat[2] < 0.1, "{flat:?}");
        assert!(paper.faces.iter().flatten().all(|i| usize::from(*i) < points.len()));
        assert!((f64::from(paper.keys.last().unwrap().time) - FLAT).abs() < 0.05);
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
