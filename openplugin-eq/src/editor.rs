// SPDX-License-Identifier: MIT
// Copyright (c) 2026 Marcos Quirino Deida
//! The FreEQ editor, one for every format and the standalone app.
//!
//! The plot shows the analyser (input as a line, output as a fill), each band's own curve in
//! its colour, the sum in white, and a node per band. Under it sit six band cards: filter type
//! keys and three value boxes. On the right are the input and output meters, trim and phase.
//!
//! Everything is laid out in a 980×640 design space and scaled to the window. What does not
//! move (panels, grid, legends) is a cached layer. What moves is painted over it, and only in
//! the regions that changed.

use std::sync::Arc;

use openplugin::core::editor::{
    AccessAction, AccessNode, AccessRange, DamageRect, DamageTracker, Key, Modifiers, ParamMenu, ParamMenuAction,
    SizeRange, TextEdit, Tooltip,
};
use openplugin::core::{Editor, EditorHost, EditorState, Frame};
use openplugin::dri::goodlookindri::color::Color;
use openplugin::dri::goodlookindri::scene::{Point, Rect as GlRect, Scene};
use openplugin::dri::goodlookindri::spectrum::{self, Analyser, SampleRing};
use openplugin::dri::text as type_metrics;
use openplugin::dri::{Area, Control, ControlSet, SceneCanvas};

use crate::dsp::{band_curve, band_is_flat, Meter, MeterReading, LINEAR_LATENCY, METER_FLOOR_DB};
use crate::params::{
    freq_index, gain_index, q_index, type_index, AUTOGAIN_INDEX, BANDS, BAND_COLOR, DELTA_INDEX, PARAMS, PARAM_COUNT,
    PHASE_INDEX, TRIM_INDEX,
    TYPE_CHOICES,
};
use crate::plugin::Shared;

/// The opening size, in points.
pub const WIDTH: u32 = 980;
pub const HEIGHT: u32 = 640;
/// The smallest and largest size. The smallest keeps every label at 8 points or more.
pub const MIN_SIZE: (u32, u32) = (784, 512);
pub const MAX_SIZE: (u32, u32) = (1568, 1024);

const DESIGN_W: f32 = WIDTH as f32;
const DESIGN_H: f32 = HEIGHT as f32;

// Palette, `0xRRGGBB`. Graphite panels on a near-black ground, one mint accent, and a hue per
// band from `BAND_COLOR`.
const GROUND_TOP: u32 = 0x171A23;
const GROUND_BOTTOM: u32 = 0x0D0F15;
const PANEL: u32 = 0x1B1F2A;
const PANEL_EDGE: u32 = 0x2B3142;
const RAISED: u32 = 0x2A3040;
const WELL: u32 = 0x0F1218;
const WELL_EDGE: u32 = 0x272C3A;
const WELL_HOVER: u32 = 0x4A5368;
const PLOT_GROUND: u32 = 0x0C0E14;
const INK: u32 = 0xE9ECF3;
const MUTED: u32 = 0x8891A7;
// Labels on the panel ground: the nearest value on this hue that is 3 to 1 on PANEL (#1B1F2A).
const FAINT: u32 = 0x61697E;
// The header tag: FAINT's hue, lifted to 3 to 1 on the header ground.
const TAG: u32 = 0x5E667B;
const ACCENT: u32 = 0x5EEAD4;
const ACCENT_DEEP: u32 = 0x38BDF8;
const CURVE: u32 = 0xF5F8FC;
const DARK_INK: u32 = 0x0D0F15;
const CLIP_RED: u32 = 0xFF5C6C;

/// Analyser colours from 20 Hz to 20 kHz: indigo through blue to mint, so the band hues stay
/// the brightest thing on the plot.
const SPECTRUM_RANGE: [u32; 7] = [0x5B5BD6, 0x4F74E8, 0x438EF0, 0x3AA8EA, 0x3CC2D8, 0x4FD8C0, 0x6EE7B0];

// Layout, in design units.
const PLOT: Rect = Rect { x: 24.0, y: 60.0, w: 800.0, h: 372.0 };
const GRAPH: Rect = Rect { x: 66.0, y: 76.0, w: 742.0, h: 322.0 };
const METERS: Rect = Rect { x: 836.0, y: 60.0, w: 120.0, h: 372.0 };
const OUTPUT: Rect = Rect { x: 836.0, y: 444.0, w: 120.0, h: 176.0 };
const TRIM_BOX: Rect = Rect { x: 846.0, y: 474.0, w: 100.0, h: 28.0 };
const PHASE_KEYS: Rect = Rect { x: 846.0, y: 524.0, w: 100.0, h: 66.0 };
const ANALYSER_KEYS: Rect = Rect { x: 776.0, y: 17.0, w: 180.0, h: 26.0 };
/// Everything in the header that changes.
const HEADER: Rect = Rect { x: 464.0, y: 12.0, w: 498.0, h: 36.0 };
const AUTOGAIN_KEY: Rect = Rect { x: 470.0, y: 17.0, w: 126.0, h: 26.0 };
const DELTA_KEY: Rect = Rect { x: 604.0, y: 17.0, w: 62.0, h: 26.0 };
const AMBER: u32 = 0xFBBF24;
const CARD_Y: f32 = 444.0;
const CARD_W: f32 = 126.0;
const CARD_H: f32 = 176.0;
const CARD_PITCH: f32 = 134.8;

const METER_TOP_DB: f32 = 6.0;
const METER_BOTTOM_DB: f32 = -60.0;
const METER_TRACK_Y: f32 = 108.0;
const METER_TRACK_H: f32 = 292.0;
const METER_BAR_W: f32 = 12.0;

/// The analyser's level range, top and bottom of the graph, in dB.
const SPECTRUM_TOP_DB: f32 = -10.0;
const SPECTRUM_BOTTOM_DB: f32 = -90.0;
const FFT_SIZE: usize = 4096;

/// Points along a curve: one every four design units.
const STEPS: usize = 185;
const NODE_RADIUS: f32 = 11.0;
/// Design units of vertical drag for a value box's whole range.
const DRAG_RANGE: f32 = 200.0;

fn card(band: usize) -> Rect {
    Rect { x: 24.0 + band as f32 * CARD_PITCH, y: CARD_Y, w: CARD_W, h: CARD_H }
}

/// Where a parameter's control answers the mouse, in design units.
fn control_rect(param: usize) -> Rect {
    if param == TRIM_INDEX {
        return TRIM_BOX;
    }
    if param == PHASE_INDEX {
        return PHASE_KEYS;
    }
    if param == AUTOGAIN_INDEX {
        return AUTOGAIN_KEY;
    }
    if param == DELTA_INDEX {
        return DELTA_KEY;
    }
    let card = card(param / 4);
    match param % 4 {
        0 => Rect { x: card.x + 8.0, y: card.y + 36.0, w: 110.0, h: 24.0 },
        // Frequency, then gain, then Q.
        row => Rect { x: card.x + 8.0, y: card.y + 68.0 + (row - 1) as f32 * 34.0, w: 110.0, h: 28.0 },
    }
}

/// The panel a parameter's control is drawn in: the region to repaint when it changes.
fn region_of(param: usize) -> Rect {
    if param == AUTOGAIN_INDEX || param == DELTA_INDEX {
        HEADER
    } else if param >= BANDS * 4 {
        OUTPUT
    } else {
        card(param / 4)
    }
}

fn analyser_key(index: usize) -> Rect {
    let w = ANALYSER_KEYS.w / 3.0;
    Rect { x: ANALYSER_KEYS.x + index as f32 * w, y: ANALYSER_KEYS.y, w, h: ANALYSER_KEYS.h }
}

/// What the analyser behind the curves is doing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SpectrumMode {
    /// Follows the audio.
    #[default]
    Live,
    /// Keeps the picture it had when it was frozen.
    Frozen,
    /// Not drawn and not analysed.
    Off,
}

const MODES: [(SpectrumMode, &str); 3] =
    [(SpectrumMode::Live, "LIVE"), (SpectrumMode::Frozen, "FREEZE"), (SpectrumMode::Off, "OFF")];

/// One analyser and its picture: a level per column of the graph.
struct Trace {
    analyser: Analyser,
    columns: Vec<f32>,
    raw: Vec<f32>,
    scratch: Vec<f32>,
    prefix: Vec<f64>,
}

impl Trace {
    fn new() -> Self {
        let mut analyser = Analyser::default();
        analyser.set_tilt(3.0);
        analyser.set_fall(30.0);
        analyser.configure(FFT_SIZE, 48000.0);
        Self {
            analyser,
            columns: vec![spectrum::FLOOR_DB; STEPS],
            raw: vec![spectrum::FLOOR_DB; STEPS],
            scratch: vec![0.0; STEPS],
            prefix: vec![0.0; STEPS + 1],
        }
    }

    fn update(&mut self, ring: &SampleRing, seconds: f32, sample_rate: f32) {
        if sample_rate > 1000.0 {
            self.analyser.set_sample_rate(sample_rate as f64);
        }
        let _ = self.analyser.analyse(ring, 128);
        self.analyser.decay(seconds);
        spectrum::to_columns(self.analyser.display_db(), self.analyser.sample_rate(), STEPS, 20.0, 20000.0, &mut self.raw);
        let octaves = (20000.0f32 / 20.0).log2();
        spectrum::smooth_columns(&self.raw, &mut self.columns, octaves, 6, &mut self.scratch, &mut self.prefix);
    }

    /// What decides the pixels: two traces with the same heights draw the same picture.
    fn picture(&self) -> Vec<u32> {
        self.columns.iter().map(|&db| spectrum_y(db).to_bits()).collect()
    }
}

/// Each band's curve and their sum, in dB at `STEPS + 1` frequencies. Rebuilt only when a value
/// or the sample rate changes.
struct Curves {
    key: Option<([u32; PARAM_COUNT], u32)>,
    band: [[f32; STEPS + 1]; BANDS],
    sum: [f32; STEPS + 1],
    flat: [bool; BANDS],
}

impl Curves {
    fn new() -> Self {
        Self { key: None, band: [[0.0; STEPS + 1]; BANDS], sum: [0.0; STEPS + 1], flat: [true; BANDS] }
    }

    fn update(&mut self, values: &[f32; PARAM_COUNT], sample_rate: f32) {
        let key = (values.map(f32::to_bits), sample_rate.to_bits());
        if self.key == Some(key) {
            return;
        }
        self.key = Some(key);
        let freqs: [f32; STEPS + 1] = std::array::from_fn(|step| 20.0 * 1000.0f32.powf(step as f32 / STEPS as f32));
        self.sum = [0.0; STEPS + 1];
        for band in 0..BANDS {
            band_curve(values, band, sample_rate, &freqs, &mut self.band[band]);
            self.flat[band] = band_is_flat(values, band);
            for (sum, db) in self.sum.iter_mut().zip(self.band[band]) {
                *sum += db;
            }
        }
    }

    /// The sum at a graph x, in dB.
    fn sum_at(&self, x: f32) -> f32 {
        let at = ((x - GRAPH.x) / GRAPH.w).clamp(0.0, 1.0) * STEPS as f32;
        let index = (at as usize).min(STEPS - 1);
        self.sum[index] + (self.sum[index + 1] - self.sum[index]) * (at - index as f32)
    }
}

/// A node held by the mouse.
struct NodeDrag {
    band: usize,
    /// The second parameter the drag moves besides frequency: gain, or Q for a pass filter.
    second: usize,
    /// Where the node is, in design units. It follows the pointer's travel, not its position,
    /// so a fine drag works and the node does not jump under the pointer.
    x: f32,
    y: f32,
    last: (f32, f32),
}

/// What the last frame showed, to find what the next one has to repaint.
#[derive(Clone, PartialEq, Default)]
struct Seen {
    values: Option<[u32; PARAM_COUNT]>,
    hot: Option<usize>,
    tagged: Option<usize>,
    mode: SpectrumMode,
    hover_key: Option<usize>,
    post: Vec<u32>,
    pre: Vec<u32>,
    meters: [(u32, u32); 4],
    held: [u32; 2],
    /// The autogain readout: whole dB, and only while autogain is on.
    auto: Option<i32>,
    keys_active: bool,
    rate: u32,
}

pub struct FreEqEditor {
    host: EditorHost,
    controls: ControlSet,
    modifiers: Modifiers,
    keys_active: bool,
    values: [f32; PARAM_COUNT],
    shared: Option<Arc<Shared>>,
    sample_rate: f32,
    size: (u32, u32),
    canvas: SceneCanvas,
    damage: DamageTracker,
    /// The scale of the last frame.
    drawn_scale: Option<u32>,
    /// Repaint everything on every frame. For tests that compare it with partial repaints.
    always_full: bool,
    mode: SpectrumMode,
    post: Trace,
    pre: Trace,
    meters: [Meter; 4],
    /// The highest level each pair has shown since the meters were last clicked, in dB.
    held: [f32; 2],
    /// The autogain the engine applies, in dB.
    auto_db: f32,
    curves: Curves,
    drag: Option<NodeDrag>,
    hover_node: Option<usize>,
    hover_key: Option<usize>,
    seen: Seen,
}

/// [`openplugin::core::EditorFactory`] for every format.
pub fn make_editor(host: EditorHost) -> Option<Box<dyn Editor>> {
    Some(Box::new(FreEqEditor::new(host)))
}

fn controls_for(host: EditorHost, place: &Place) -> ControlSet {
    let mut set = ControlSet::new(host);
    for (param, info) in PARAMS.iter().enumerate() {
        let r = device(place, control_rect(param));
        let area = Area::rect(r.x, r.y, r.w, r.h);
        set.add(if param == AUTOGAIN_INDEX {
            Control::toggle(area, param, info).tooltip("Autogain: keeps the output as loud as the input")
        } else if param == DELTA_INDEX {
            Control::toggle(area, param, info).tooltip("Delta: play only what the equaliser adds or removes")
        } else if param == PHASE_INDEX {
            Control::key_bank(area, param, info, true)
        } else if param < BANDS * 4 && param % 4 == 0 {
            Control::key_bank(area, param, info, false)
        } else {
            Control::knob(area, param, info).drag_range(DRAG_RANGE * place.s)
        });
    }
    set
}

impl FreEqEditor {
    pub fn new(host: EditorHost) -> Self {
        let values = std::array::from_fn(|index| PARAMS[index].default);
        Self {
            controls: controls_for(host.clone(), &place_of(DESIGN_W, DESIGN_H)),
            host,
            modifiers: Modifiers::NONE,
            keys_active: true,
            values,
            shared: None,
            sample_rate: 48000.0,
            size: (WIDTH, HEIGHT),
            canvas: SceneCanvas::new(DESIGN_W, DESIGN_H),
            damage: DamageTracker::new(),
            drawn_scale: None,
            always_full: false,
            mode: SpectrumMode::Live,
            post: Trace::new(),
            pre: Trace::new(),
            meters: [Meter::new(); 4],
            held: [METER_FLOOR_DB; 2],
            auto_db: 0.0,
            curves: Curves::new(),
            drag: None,
            hover_node: None,
            hover_key: None,
            seen: Seen::default(),
        }
    }

    pub fn values(&self) -> &[f32; PARAM_COUNT] {
        &self.values
    }

    pub fn analyser_mode(&self) -> SpectrumMode {
        self.mode
    }

    pub fn set_analyser_mode(&mut self, mode: SpectrumMode) {
        self.mode = mode;
    }

    /// The analyser of the output.
    pub fn analyser(&self) -> &Analyser {
        &self.post.analyser
    }

    /// Input left and right, then output left and right.
    pub fn meters(&self) -> [MeterReading; 4] {
        self.meters.map(|meter| meter.reading())
    }

    /// The number above the input pair and the output pair: the highest level since the last click.
    pub fn held_peaks(&self) -> [f32; 2] {
        self.held
    }

    /// Repaint the whole frame every time, as an editor without damage rectangles would.
    pub fn set_always_full(&mut self, on: bool) {
        self.always_full = on;
    }

    fn place(&self) -> Place {
        place_of(self.size.0 as f32, self.size.1 as f32)
    }

    /// Where band `band`'s node is, in points.
    pub fn node_point(&mut self, band: usize) -> (f32, f32) {
        self.curves.update(&self.values, self.sample_rate);
        let (x, y) = node_position(&self.values, &self.curves, band);
        let place = self.place();
        (dx(&place, x), dy(&place, y))
    }

    /// Where a parameter's control is, in points: x, y, width, height.
    pub fn control_bounds(&self, param: usize) -> (f32, f32, f32, f32) {
        let r = device(&self.place(), control_rect(param));
        (r.x, r.y, r.w, r.h)
    }

    /// Where the analyser key for `mode` is, in points.
    pub fn analyser_key_bounds(&self, mode: SpectrumMode) -> (f32, f32, f32, f32) {
        let index = MODES.iter().position(|(m, _)| *m == mode).unwrap_or(0);
        let r = device(&self.place(), analyser_key(index));
        (r.x, r.y, r.w, r.h)
    }

    /// The graph, in points: where a click hits no control unless a node is there.
    pub fn graph_bounds(&self) -> (f32, f32, f32, f32) {
        let r = device(&self.place(), GRAPH);
        (r.x, r.y, r.w, r.h)
    }

    /// Everything the editor draws at its current size, as one scene. For tests.
    pub fn scene(&mut self) -> Scene {
        self.sync_controls();
        self.curves.update(&self.values, self.sample_rate);
        let place = self.place();
        let mut scene = Scene::new();
        paint_static(&mut scene, &place, self.size);
        paint_moving(&mut scene, &self.view(1.0), &|_| true);
        scene
    }

    fn view(&self, scale: f32) -> View<'_> {
        View {
            place: self.place(),
            scale,
            values: &self.values,
            curves: &self.curves,
            controls: &self.controls,
            keys_active: self.keys_active,
            mode: self.mode,
            post: &self.post.columns,
            pre: &self.pre.columns,
            meters: self.meters(),
            held: self.held,
            auto: shown_autogain(&self.values, self.auto_db),
            hot: self.hot(),
            tagged: self.tagged(),
            hover_key: self.hover_key,
        }
    }

    /// The band to bring forward: the node held or under the pointer, or the band of the card
    /// control held or under the pointer.
    fn hot(&self) -> Option<usize> {
        self.tagged().or_else(|| {
            let id = self.controls.pressed().or(self.controls.hovered())?;
            let param = self.controls.get(id)?.param;
            (param < BANDS * 4).then_some(param / 4)
        })
    }

    /// The node that shows its values beside it.
    fn tagged(&self) -> Option<usize> {
        self.drag.as_ref().map(|drag| drag.band).or(self.hover_node)
    }

    fn to_design(&self, x: f32, y: f32) -> (f32, f32) {
        let place = self.place();
        ((x - place.ox) / place.s, (y - place.oy) / place.s)
    }

    fn node_at(&mut self, x: f32, y: f32) -> Option<usize> {
        self.curves.update(&self.values, self.sample_rate);
        (0..BANDS).rev().find(|&band| {
            let (nx, ny) = node_position(&self.values, &self.curves, band);
            (x - nx).hypot(y - ny) < NODE_RADIUS + 3.0
        })
    }

    /// Set a value from the editor's own input: the picture, the control and the host.
    fn perform(&mut self, param: usize, value: f32) {
        let value = PARAMS[param].clamp(value);
        if value != self.values[param] {
            self.values[param] = value;
            self.controls.param_changed(param, value);
            self.host.perform(param, value);
        }
    }

    /// A control the set moved has the new value before the host echoes it. Called after every
    /// input the set handles, so the picture and the nodes never work from an older value.
    fn sync_controls(&mut self) {
        for control in self.controls.iter() {
            self.values[control.param] = control.value();
        }
    }

    /// Mark what changed since the last frame.
    fn collect_damage(&mut self) {
        let place = self.place();
        let add = |damage: &mut DamageTracker, rect: Rect| {
            let r = device(&place, rect);
            damage.add(DamageRect::new(r.x - 2.0, r.y - 2.0, r.w + 4.0, r.h + 4.0));
        };
        for id in self.controls.take_changed() {
            if let Some(param) = self.controls.get(id).map(|control| control.param) {
                add(&mut self.damage, region_of(param));
            }
        }
        self.sync_controls();
        let now = Seen {
            values: Some(self.values.map(f32::to_bits)),
            hot: self.hot(),
            tagged: self.tagged(),
            mode: self.mode,
            hover_key: self.hover_key,
            post: if self.mode == SpectrumMode::Off { Vec::new() } else { self.post.picture() },
            pre: if self.mode == SpectrumMode::Off { Vec::new() } else { self.pre.picture() },
            meters: self.meters().map(|m| (m.level_db.to_bits(), m.hold_db.to_bits())),
            held: self.held.map(f32::to_bits),
            auto: shown_autogain(&self.values, self.auto_db),
            keys_active: self.keys_active,
            rate: self.sample_rate.to_bits(),
        };
        let was = &self.seen;
        let mut plot = now.tagged != was.tagged || now.mode != was.mode || now.post != was.post || now.pre != was.pre || now.rate != was.rate;
        match (now.values, was.values) {
            (Some(new), Some(old)) => {
                for param in (0..PARAM_COUNT).filter(|&param| new[param] != old[param]) {
                    add(&mut self.damage, region_of(param));
                    plot |= param != TRIM_INDEX && param != AUTOGAIN_INDEX;
                }
            }
            _ => self.damage.add_all(),
        }
        if now.hot != was.hot {
            plot = true;
            for band in [now.hot, was.hot].into_iter().flatten() {
                add(&mut self.damage, card(band));
            }
        }
        if plot {
            add(&mut self.damage, PLOT);
        }
        if now.mode != was.mode || now.hover_key != was.hover_key || now.auto != was.auto {
            add(&mut self.damage, HEADER);
        }
        if now.meters != was.meters || now.held != was.held {
            add(&mut self.damage, METERS);
        }
        if now.keys_active != was.keys_active {
            if let Some(param) = self.controls.focused().and_then(|id| self.controls.get(id)).map(|c| c.param) {
                add(&mut self.damage, region_of(param));
            }
        }
        self.seen = now;
        if self.always_full {
            self.damage.add_all();
        }
    }

    fn release_node(&mut self) {
        if let Some(drag) = self.drag.take() {
            self.host.end(freq_index(drag.band));
            self.host.end(drag.second);
        }
    }
}

impl Drop for FreEqEditor {
    fn drop(&mut self) {
        if let Some(shared) = &self.shared {
            shared.watch(false);
        }
    }
}

impl Editor for FreEqEditor {
    fn size(&self) -> (u32, u32) {
        self.size
    }

    fn size_range(&self) -> SizeRange {
        SizeRange::between(MIN_SIZE, MAX_SIZE).with_aspect(WIDTH, HEIGHT)
    }

    fn resize(&mut self, width: u32, height: u32) {
        let size = self.size_range().clamp(width, height);
        if size == self.size {
            return;
        }
        self.release_node();
        self.size = size;
        self.damage.add_all();
        self.canvas.resize(size.0 as f32, size.1 as f32);
        // New hit areas at the new size. The values carry over without a gesture.
        let focus = self.controls.focused();
        self.controls = controls_for(self.host.clone(), &self.place());
        self.controls.set_modifiers(self.modifiers);
        self.controls.set_focus(focus);
        for (param, value) in self.values.into_iter().enumerate() {
            self.controls.param_changed(param, value);
        }
    }

    fn bind(&mut self, state: Option<EditorState>) {
        if let Some(old) = self.shared.take() {
            old.watch(false);
        }
        self.shared = state.and_then(|state| state.downcast::<Shared>().ok());
        if let Some(shared) = &self.shared {
            shared.watch(true);
        }
    }

    fn param_changed(&mut self, index: usize, plain: f32) {
        if index < PARAM_COUNT {
            self.values[index] = plain;
            self.controls.param_changed(index, plain);
        }
    }

    fn tick(&mut self, dt: f32) {
        let Some(shared) = self.shared.clone() else { return };
        let dt = dt.clamp(0.0, 0.25);
        self.sample_rate = shared.sample_rate();
        for (index, meter) in self.meters.iter_mut().enumerate() {
            meter.push(shared.take_peak(index), dt);
            self.held[index / 2] = self.held[index / 2].max(meter.reading().level_db);
        }
        self.auto_db = shared.autogain_db();
        if self.mode == SpectrumMode::Live {
            self.post.update(&shared.post, dt, self.sample_rate);
            self.pre.update(&shared.pre, dt, self.sample_rate);
        }
    }

    fn damage(&mut self) -> Option<Vec<DamageRect>> {
        self.collect_damage();
        self.damage.pending().map(<[DamageRect]>::to_vec)
    }

    fn render(&mut self, scale: f32) -> Frame<'_> {
        self.collect_damage();
        self.curves.update(&self.values, self.sample_rate);
        // The canvas replays the whole moving scene once per rectangle, so it gets one: their union.
        let mut damage: Option<Vec<DamageRect>> = self.damage.pending().map(|rects| {
            let mut rects = rects.iter();
            let first = rects.next().copied();
            first.map(|first| rects.fold(first, |all, rect| all.union(rect))).into_iter().collect()
        });
        self.damage.clear();
        // The canvas repaints everything at a new scale, and when the rectangle covers most of
        // the frame (its limit is 0.6). Then every region has to be painted, so say so here.
        let frame_area = (self.size.0 * self.size.1) as f32;
        let large = damage.as_ref().is_some_and(|rects| rects.iter().any(|r| !r.is_finite() || r.w * r.h > 0.58 * frame_area));
        if large || self.drawn_scale != Some(scale.to_bits()) {
            damage = None;
        }
        self.drawn_scale = Some(scale.to_bits());
        let view = View {
            place: place_of(self.size.0 as f32, self.size.1 as f32),
            scale,
            values: &self.values,
            curves: &self.curves,
            controls: &self.controls,
            keys_active: self.keys_active,
            mode: self.mode,
            post: &self.post.columns,
            pre: &self.pre.columns,
            meters: self.meters.map(|meter| meter.reading()),
            held: self.held,
            auto: self.seen.auto,
            hot: self.seen.hot,
            tagged: self.seen.tagged,
            hover_key: self.hover_key,
        };
        let size = self.size;
        let touched = |rect: Rect| {
            let r = device(&view.place, rect);
            let r = DamageRect::new(r.x - 2.0, r.y - 2.0, r.w + 4.0, r.h + 4.0);
            damage.as_ref().is_none_or(|rects| rects.iter().any(|d| d.touches(&r)))
        };
        self.canvas.frame_damaged(
            scale,
            0,
            |list| {
                let mut scene = Scene::new();
                paint_static(&mut scene, &view.place, size);
                list.append(scene);
            },
            |list| {
                let mut scene = Scene::new();
                paint_moving(&mut scene, &view, &touched);
                list.append(scene);
            },
            damage.as_deref(),
        )
    }

    fn modifiers_changed(&mut self, modifiers: Modifiers) {
        self.modifiers = modifiers;
        self.controls.set_modifiers(modifiers);
    }

    fn mouse_down(&mut self, x: f32, y: f32, clicks: u32) {
        let (px, py) = self.to_design(x, y);
        if let Some(band) = self.node_at(px, py) {
            let pass = is_pass(kind_of(&self.values, band));
            if clicks >= 2 {
                // A double click flattens the band.
                if !pass {
                    self.values[gain_index(band)] = 0.0;
                    self.controls.param_changed(gain_index(band), 0.0);
                    self.host.set(gain_index(band), 0.0);
                }
                return;
            }
            self.controls.set_focus(None);
            let (nx, ny) = node_position(&self.values, &self.curves, band);
            let second = if pass { q_index(band) } else { gain_index(band) };
            self.host.begin(freq_index(band));
            self.host.begin(second);
            self.drag = Some(NodeDrag { band, second, x: nx, y: ny, last: (px, py) });
            return;
        }
        if let Some(index) = (0..3).find(|&index| contains(analyser_key(index), px, py)) {
            self.mode = MODES[index].0;
            return;
        }
        if contains(METERS, px, py) {
            // A click clears the held peaks.
            self.meters = [Meter::new(); 4];
            self.held = [METER_FLOOR_DB; 2];
            return;
        }
        self.controls.mouse_down(x, y, clicks);
        self.sync_controls();
    }

    fn mouse_move(&mut self, x: f32, y: f32) {
        let (px, py) = self.to_design(x, y);
        let Some(drag) = self.drag.as_mut() else {
            self.hover_node = if self.controls.pressed().is_some() { None } else { self.node_at(px, py) };
            self.hover_key = (0..3).find(|&index| contains(analyser_key(index), px, py));
            if self.hover_node.is_some() {
                self.controls.mouse_exit();
            } else {
                self.controls.mouse_move(x, y);
                self.sync_controls();
            }
            return;
        };
        let fine = if self.modifiers.fine() { 0.1 } else { 1.0 };
        let travel = ((px - drag.last.0) * fine, (py - drag.last.1) * fine);
        drag.last = (px, py);
        drag.x = (drag.x + travel.0).clamp(GRAPH.x, GRAPH.right());
        let (band, second) = (drag.band, drag.second);
        let second_value = if second == q_index(band) {
            // A pass filter has no gain: up and down is its resonance.
            let info = &PARAMS[second];
            info.from_normalized(info.to_normalized(self.values[second]) - travel.1 / DRAG_RANGE)
        } else {
            drag.y = (drag.y + travel.1).clamp(GRAPH.y, GRAPH.bottom());
            y_to_db(drag.y)
        };
        let freq = x_to_freq(drag.x);
        self.perform(freq_index(band), freq);
        self.perform(second, second_value);
    }

    fn mouse_up(&mut self, x: f32, y: f32) {
        if self.drag.is_some() {
            self.mouse_move(x, y);
            self.release_node();
        } else {
            self.controls.mouse_up(x, y);
            self.sync_controls();
        }
        self.mouse_move(x, y);
    }

    fn wheel(&mut self, x: f32, y: f32, dy: f32) {
        let (px, py) = self.to_design(x, y);
        if self.drag.is_some() || !dy.is_finite() {
            return;
        }
        if let Some(band) = self.node_at(px, py) {
            // The wheel over a node is its Q.
            let fine = if self.modifiers.fine() { 0.1 } else { 1.0 };
            let (param, info) = (q_index(band), &PARAMS[q_index(band)]);
            let value = info.from_normalized(info.to_normalized(self.values[param]) + dy * 0.02 * fine);
            if value != self.values[param] {
                self.values[param] = value;
                self.controls.param_changed(param, value);
                self.host.set(param, value);
            }
            return;
        }
        self.controls.wheel(x, y, dy);
        self.sync_controls();
    }

    fn right_mouse_down(&mut self, x: f32, y: f32) -> bool {
        let (px, py) = self.to_design(x, y);
        if let Some(band) = self.node_at(px, py) {
            let param = if is_pass(kind_of(&self.values, band)) { freq_index(band) } else { gain_index(band) };
            self.host.context_menu(param, x, y);
            return true;
        }
        self.controls.context_click(x, y)
    }

    fn take_param_menu(&mut self) -> Option<ParamMenu> {
        self.controls.take_param_menu()
    }

    fn param_menu_action(&mut self, param: u32, action: ParamMenuAction) -> Option<String> {
        let text = self.controls.param_menu_action(param, action);
        self.sync_controls();
        text
    }

    fn take_text_edit(&mut self) -> Option<TextEdit> {
        self.controls.take_text_edit()
    }

    fn text_edit_commit(&mut self, text: &str) -> bool {
        let accepted = self.controls.text_edit_commit(text);
        self.sync_controls();
        accepted
    }

    fn text_edit_cancel(&mut self) {
        self.controls.text_edit_cancel();
    }

    fn tooltips(&self) -> Vec<Tooltip> {
        let place = self.place();
        let tip = |rect: Rect, text: &str| {
            let r = device(&place, rect);
            Tooltip { rect: DamageRect::new(r.x, r.y, r.w, r.h), text: text.to_string() }
        };
        let mut tips = self.controls.tooltips();
        tips.push(tip(ANALYSER_KEYS, "Analyser. The line is the input, the fill is the output."));
        tips.push(tip(METERS, "Input and output peak. Click to clear the held peaks."));
        tips
    }

    fn wants_keys(&self) -> bool {
        self.controls.wants_keys()
    }

    fn key_down(&mut self, key: Key, modifiers: Modifiers) -> bool {
        let used = self.controls.key_down(key, modifiers);
        self.sync_controls();
        used
    }

    fn key_up(&mut self, key: Key, modifiers: Modifiers) -> bool {
        self.controls.key_up(key, modifiers)
    }

    fn focus_changed(&mut self, focused: bool) {
        self.keys_active = focused;
        if !focused {
            self.controls.release_keys();
        }
    }

    fn accessibility_nodes(&self) -> Vec<AccessNode> {
        self.controls.accessibility_nodes()
    }

    fn accessibility_action(&mut self, node: usize, action: AccessAction) -> bool {
        let done = self.controls.accessibility_action(node, action);
        self.sync_controls();
        done
    }

    fn accessibility_range(&self, node: usize) -> Option<AccessRange> {
        self.controls.accessibility_range(node)
    }

    fn accessibility_set_value(&mut self, node: usize, value: f64) -> bool {
        let done = self.controls.accessibility_set_value(node, value);
        self.sync_controls();
        done
    }

    fn accessibility_focus(&mut self, node: usize) -> bool {
        self.controls.accessibility_focus(node)
    }
}

/// What one frame draws from.
struct View<'a> {
    place: Place,
    /// Device pixels per point.
    scale: f32,
    values: &'a [f32; PARAM_COUNT],
    curves: &'a Curves,
    controls: &'a ControlSet,
    keys_active: bool,
    mode: SpectrumMode,
    post: &'a [f32],
    pre: &'a [f32],
    meters: [MeterReading; 4],
    held: [f32; 2],
    auto: Option<i32>,
    hot: Option<usize>,
    tagged: Option<usize>,
    hover_key: Option<usize>,
}

#[derive(Clone, Copy)]
struct Place {
    s: f32,
    ox: f32,
    oy: f32,
}

fn place_of(width: f32, height: f32) -> Place {
    let s = (width / DESIGN_W).min(height / DESIGN_H).max(0.001);
    Place { s, ox: (width - DESIGN_W * s) * 0.5, oy: (height - DESIGN_H * s) * 0.5 }
}

#[derive(Clone, Copy)]
struct Rect {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}

impl Rect {
    fn cx(self) -> f32 {
        self.x + self.w * 0.5
    }

    fn cy(self) -> f32 {
        self.y + self.h * 0.5
    }

    fn bottom(self) -> f32 {
        self.y + self.h
    }

    fn right(self) -> f32 {
        self.x + self.w
    }
}

fn contains(rect: Rect, x: f32, y: f32) -> bool {
    x >= rect.x && y >= rect.y && x < rect.right() && y < rect.bottom()
}

fn rgb(hex: u32) -> Color {
    Color(0xff00_0000 | hex)
}

fn rgba(hex: u32, alpha: f32) -> Color {
    rgb(hex).with_alpha(alpha)
}

fn band_color(band: usize) -> Color {
    let (r, g, b) = BAND_COLOR[band];
    let byte = |channel: f32| (channel.clamp(0.0, 1.0) * 255.0).round() as u32;
    Color::rgba(byte(r), byte(g), byte(b), 255)
}

fn dx(place: &Place, x: f32) -> f32 {
    place.ox + x * place.s
}

fn dy(place: &Place, y: f32) -> f32 {
    place.oy + y * place.s
}

fn ds(place: &Place, v: f32) -> f32 {
    v * place.s
}

fn device(place: &Place, rect: Rect) -> GlRect {
    GlRect::new(dx(place, rect.x), dy(place, rect.y), ds(place, rect.w), ds(place, rect.h))
}

fn point(place: &Place, x: f32, y: f32) -> Point {
    Point::new(dx(place, x), dy(place, y))
}

fn round(scene: &mut Scene, place: &Place, rect: Rect, radius: f32, top: Color, bottom: Color) {
    scene.fill_round(device(place, rect), ds(place, radius), top, bottom, true);
}

/// A one-unit border. Four lines and four arcs, because a stroked round rectangle makes the
/// software rasteriser visit every pixel inside it.
fn outline(scene: &mut Scene, place: &Place, rect: Rect, radius: f32, color: Color, width: f32) {
    use std::f32::consts::{FRAC_PI_2, PI};
    let r = radius.min(rect.w * 0.5).min(rect.h * 0.5);
    let (left, top, right, bottom) = (rect.x, rect.y, rect.right(), rect.bottom());
    rule(scene, place, left + r, top, right - r, top, color, width);
    rule(scene, place, left + r, bottom, right - r, bottom, color, width);
    rule(scene, place, left, top + r, left, bottom - r, color, width);
    rule(scene, place, right, top + r, right, bottom - r, color, width);
    let corners = [
        (left + r, top + r, PI),
        (right - r, top + r, PI + FRAC_PI_2),
        (right - r, bottom - r, 0.0),
        (left + r, bottom - r, FRAC_PI_2),
    ];
    for (cx, cy, from) in corners {
        scene.stroke_arc(point(place, cx, cy), ds(place, r), from, from + FRAC_PI_2, color, ds(place, width));
    }
}

/// A raised card: the surface every group of controls sits on.
fn panel(scene: &mut Scene, place: &Place, rect: Rect, radius: f32) {
    round(scene, place, rect, radius, rgb(PANEL), rgb(PANEL));
    outline(scene, place, rect, radius, rgb(PANEL_EDGE), 1.0);
}

fn circle(scene: &mut Scene, place: &Place, cx: f32, cy: f32, radius: f32, color: Color) {
    let r = ds(place, radius);
    scene.fill_ellipse_solid(GlRect::new(dx(place, cx) - r, dy(place, cy) - r, r * 2.0, r * 2.0), color);
}

fn ring(scene: &mut Scene, place: &Place, cx: f32, cy: f32, radius: f32, color: Color, width: f32) {
    let r = ds(place, radius);
    scene.stroke_ellipse(GlRect::new(dx(place, cx) - r, dy(place, cy) - r, r * 2.0, r * 2.0), color, ds(place, width));
}

#[allow(clippy::too_many_arguments, reason = "a drawing primitive: every argument is one plain value of the shape")]
fn rule(scene: &mut Scene, place: &Place, x1: f32, y1: f32, x2: f32, y2: f32, color: Color, width: f32) {
    scene.line(point(place, x1, y1), point(place, x2, y2), color, ds(place, width));
}

/// `y` is the middle of the line of text. `center` also centers it on `x`.
#[allow(clippy::too_many_arguments, reason = "a drawing primitive: every argument is one plain value of the shape")]
fn text(scene: &mut Scene, place: &Place, label: impl Into<String>, x: f32, y: f32, size: f32, color: Color, center: bool) {
    scene.text(point(place, x, y), label, color, ds(place, size), center);
}

/// Right edge of the text sits on `right`.
fn text_right(scene: &mut Scene, place: &Place, label: &str, right: f32, y: f32, size: f32, color: Color) {
    text(scene, place, label, right - type_metrics::width(label, size), y, size, color, false);
}

/// A curve through `points` (design units), drawn in pieces of eight segments. The rasteriser
/// tests every segment of a polyline at every pixel of its box, so short pieces with small
/// boxes cost far less than one long line. The colour must be opaque: pieces share their ends.
fn curve(scene: &mut Scene, place: &Place, points: &[(f32, f32)], color: Color, width: f32) {
    const PIECE: usize = 8;
    let mut from = 0;
    while from + 1 < points.len() {
        let to = (from + PIECE).min(points.len() - 1);
        let piece = points[from..=to].iter().map(|&(x, y)| point(place, x, y)).collect();
        scene.stroke_poly(piece, color, ds(place, width), false);
        from = to;
    }
}

/// Fills between a curve and the line `base` (design units), one device-pixel column at a time,
/// in one flat colour. A polygon this size would be tested against every pixel of the graph.
/// Eight columns share one rectangle up to the part they have in common, and each adds only
/// its own end. Every edge sits on a whole device pixel, so neighbours leave no seam.
fn area(scene: &mut Scene, place: &Place, scale: f32, ys: &[f32; STEPS + 1], base: f32, color: impl Fn(f32) -> Color) {
    const GROUP: usize = 8;
    let snap = |v: f32| (v * scale).round() / scale;
    let step = scale.round().max(1.0) / scale;
    let left = snap(dx(place, GRAPH.x));
    let span = ds(place, GRAPH.w);
    let columns = (span / step).floor() as usize;
    let base = snap(dy(place, base));
    let y_at = |column: usize| {
        let at = (((column as f32 + 0.5) * step) / span).clamp(0.0, 1.0) * STEPS as f32;
        let index = (at as usize).min(STEPS - 1);
        snap(dy(place, ys[index] + (ys[index + 1] - ys[index]) * (at - index as f32)))
    };
    let pixel = 0.5 / scale;
    let rect = |scene: &mut Scene, column: usize, count: usize, from: f32, to: f32, color: Color| {
        if (to - from).abs() > pixel {
            let r = GlRect::new(left + column as f32 * step, from.min(to), count as f32 * step, (to - from).abs());
            scene.fill_rect(r, color, color, true);
        }
    };
    for first in (0..columns).step_by(GROUP) {
        let count = GROUP.min(columns - first);
        let color = color((first as f32 + count as f32 * 0.5) / columns as f32);
        let ends: [f32; GROUP] = std::array::from_fn(|i| if i < count { y_at(first + i) } else { base });
        let ends = &ends[..count];
        let above = ends.iter().all(|&y| y <= base);
        let below = ends.iter().all(|&y| y >= base);
        // The end nearest the base line is what the whole group covers.
        let shared = if above {
            ends.iter().copied().fold(f32::MIN, f32::max)
        } else if below {
            ends.iter().copied().fold(f32::MAX, f32::min)
        } else {
            base
        };
        rect(scene, first, count, base, shared, color);
        for (i, &y) in ends.iter().enumerate() {
            rect(scene, first + i, 1, shared, y, color);
        }
    }
}

fn shown(value: f32) -> f32 {
    if value.abs() < 5.0e-4 { 0.0 } else { value }
}

/// 0 peak, 1 high pass, 2 low pass, 3 low shelf, 4 high shelf.
fn kind_of(values: &[f32; PARAM_COUNT], band: usize) -> usize {
    values[type_index(band)].round().clamp(0.0, 4.0) as usize
}

/// High pass and low pass have no gain.
fn is_pass(kind: usize) -> bool {
    kind == 1 || kind == 2
}

fn gain_label(db: f32) -> String {
    let db = shown(db);
    if db == 0.0 { "0.0 dB".to_string() } else { format!("{db:+.1} dB") }
}

fn freq_label(hz: f32) -> String {
    let hz = hz.clamp(20.0, 20000.0);
    if hz < 999.5 {
        format!("{hz:.0} Hz")
    } else if hz < 9995.0 {
        format!("{:.2} kHz", hz / 1000.0)
    } else {
        format!("{:.1} kHz", hz / 1000.0)
    }
}

fn x_to_freq(x: f32) -> f32 {
    let t = ((x - GRAPH.x) / GRAPH.w).clamp(0.0, 1.0);
    20.0 * (20000.0_f32 / 20.0).powf(t)
}

fn y_to_db(y: f32) -> f32 {
    let t = ((y - GRAPH.y) / GRAPH.h).clamp(0.0, 1.0);
    18.0 - t * 36.0
}

fn freq_x(freq: f32) -> f32 {
    let t = (freq.max(20.0) / 20.0).ln() / (20000.0_f32 / 20.0).ln();
    GRAPH.x + t.clamp(0.0, 1.0) * GRAPH.w
}

fn gain_y(db: f32) -> f32 {
    let t = (18.0 - db.clamp(-18.0, 18.0)) / 36.0;
    GRAPH.y + t * GRAPH.h
}

fn spectrum_y(db: f32) -> f32 {
    let t = (SPECTRUM_TOP_DB - db.clamp(SPECTRUM_BOTTOM_DB, SPECTRUM_TOP_DB)) / (SPECTRUM_TOP_DB - SPECTRUM_BOTTOM_DB);
    GRAPH.y + t * GRAPH.h
}

fn meter_y(db: f32) -> f32 {
    let t = (METER_TOP_DB - db.clamp(METER_BOTTOM_DB, METER_TOP_DB)) / (METER_TOP_DB - METER_BOTTOM_DB);
    METER_TRACK_Y + t * METER_TRACK_H
}

/// Where a band's node sits. A pass filter has no gain, so its node rides the sum.
fn node_position(values: &[f32; PARAM_COUNT], curves: &Curves, band: usize) -> (f32, f32) {
    let x = freq_x(values[freq_index(band)]);
    let db = if is_pass(kind_of(values, band)) { curves.sum_at(x) } else { values[gain_index(band)] };
    (x, gain_y(db))
}

/// Left edges of the two bars of the meter pair centred on `cx`.
fn meter_lefts(cx: f32) -> [f32; 2] {
    [cx - 2.5 - METER_BAR_W, cx + 2.5]
}

fn meter_centres() -> [f32; 2] {
    [METERS.x + 30.0, METERS.right() - 30.0]
}

/// Green to -12 dB, green into yellow up to 0 dB, orange into red above it.
const METER_ZONES: [(f32, f32, u32, u32); 3] = [
    (METER_BOTTOM_DB, -12.0, 0x1FA97A, 0x4ADE80),
    (-12.0, 0.0, 0x4ADE80, 0xFACC15),
    (0.0, METER_TOP_DB, 0xFB923C, 0xEF4444),
];

fn meter_zones(scene: &mut Scene, place: &Place, x: f32, alpha: f32) {
    for (low, high, bottom, top) in METER_ZONES {
        let zone = Rect { x, y: meter_y(high), w: METER_BAR_W, h: meter_y(low) - meter_y(high) };
        scene.fill_rect(device(place, zone), rgba(top, alpha), rgba(bottom, alpha), true);
    }
}

/// Everything that never moves: the ground, the panels, the grid and the legends.
fn paint_static(scene: &mut Scene, place: &Place, size: (u32, u32)) {
    let window = GlRect::new(0.0, 0.0, size.0 as f32, size.1 as f32);
    scene.fill_rect(window, rgb(GROUND_TOP), rgb(GROUND_BOTTOM), true);

    // Header.
    let mark = Rect { x: 24.0, y: 16.0, w: 28.0, h: 28.0 };
    round(scene, place, mark, 8.0, rgb(ACCENT), rgb(ACCENT_DEEP));
    stroke_shape(scene, place, 0, 1.0, mark.cx(), mark.cy() + 1.0, 17.0, 12.0, rgb(DARK_INK), 2.0);
    let title_x = mark.right() + 10.0;
    text(scene, place, "FreEQ", title_x, 30.0, 22.0, rgb(INK), false);
    let tag_x = title_x + type_metrics::width("FreEQ", 22.0) + 12.0;
    let tag = concat!("SIX-BAND EQUALISER  \u{b7}  ", env!("CARGO_PKG_VERSION"));
    text(scene, place, tag, tag_x, 31.0, 10.5, rgb(TAG), false);
    text_right(scene, place, "ANALYSER", ANALYSER_KEYS.x - 10.0, ANALYSER_KEYS.cy(), 10.0, rgb(MUTED));
    round(scene, place, ANALYSER_KEYS, 9.0, rgb(WELL), rgb(WELL));
    outline(scene, place, ANALYSER_KEYS, 9.0, rgb(WELL_EDGE), 1.0);

    // Plot and grid.
    round(scene, place, PLOT, 14.0, rgb(PLOT_GROUND), rgb(PLOT_GROUND));
    outline(scene, place, PLOT, 14.0, rgb(PANEL_EDGE), 1.0);
    for db in [-18.0f32, -12.0, -6.0, 0.0, 6.0, 12.0, 18.0] {
        let y = gain_y(db);
        if db.abs() < 18.0 {
            rule(scene, place, GRAPH.x, y, GRAPH.right(), y, rgba(INK, if db == 0.0 { 0.22 } else { 0.07 }), 1.0);
        }
        let label = if db > 0.0 { format!("+{db:.0}") } else { format!("{db:.0}") };
        text_right(scene, place, &label, GRAPH.x - 9.0, y, 10.0, rgb(if db == 0.0 { INK } else { MUTED }));
    }
    for decade in [10.0f32, 100.0, 1000.0, 10000.0] {
        for digit in 1..10 {
            let freq = decade * digit as f32;
            if !(20.0..=20000.0).contains(&freq) {
                continue;
            }
            let x = freq_x(freq);
            let alpha = if digit == 1 { 0.12 } else { 0.045 };
            rule(scene, place, x, GRAPH.y, x, GRAPH.bottom(), rgba(INK, alpha), 1.0);
        }
    }
    for (freq, label) in [
        (20.0, "20"),
        (50.0, "50"),
        (100.0, "100"),
        (200.0, "200"),
        (500.0, "500"),
        (1000.0, "1k"),
        (2000.0, "2k"),
        (5000.0, "5k"),
        (10000.0, "10k"),
        (20000.0, "20k"),
    ] {
        text(scene, place, label, freq_x(freq), GRAPH.bottom() + 15.0, 10.0, rgb(MUTED), true);
    }

    // Meters.
    panel(scene, place, METERS, 14.0);
    for (cx, title) in meter_centres().into_iter().zip(["IN", "OUT"]) {
        text(scene, place, title, cx, 76.0, 10.5, rgb(MUTED), true);
        for (left, letter) in meter_lefts(cx).into_iter().zip(["L", "R"]) {
            let track = Rect { x: left, y: METER_TRACK_Y, w: METER_BAR_W, h: METER_TRACK_H };
            round(scene, place, track, 4.0, rgb(WELL), rgb(WELL));
            scene.clip_round(device(place, track), ds(place, 4.0));
            meter_zones(scene, place, left, 0.10);
            scene.pop_clip();
            outline(scene, place, track, 4.0, rgb(WELL_EDGE), 1.0);
            text(scene, place, letter, left + METER_BAR_W * 0.5, METER_TRACK_Y + METER_TRACK_H + 13.0, 10.0, rgb(FAINT), true);
        }
    }
    for db in [6.0f32, 0.0, -6.0, -12.0, -24.0, -36.0, -48.0, -60.0] {
        let y = meter_y(db);
        let label = if db > 0.0 { format!("+{db:.0}") } else { format!("{db:.0}") };
        text(scene, place, label, METERS.cx(), y, 10.0, rgb(if db == 0.0 { INK } else { MUTED }), true);
    }

    // Output and band cards.
    panel(scene, place, OUTPUT, 12.0);
    text(scene, place, "OUTPUT", OUTPUT.cx(), OUTPUT.y + 16.0, 10.5, rgb(MUTED), true);
    text(scene, place, "PHASE", OUTPUT.cx(), PHASE_KEYS.y - 10.0, 10.0, rgb(FAINT), true);
    for band in 0..BANDS {
        let card = card(band);
        panel(scene, place, card, 12.0);
        circle(scene, place, card.x + 19.0, card.y + 19.0, 10.0, band_color(band));
        text(scene, place, format!("{}", band + 1), card.x + 19.0, card.y + 19.0, 12.0, rgb(DARK_INK), true);
    }
}

/// Everything that can change. `touched` says whether a region is being repainted: a region
/// that is not is skipped, and what is drawn for a region stays inside it.
fn paint_moving(scene: &mut Scene, view: &View, touched: &dyn Fn(Rect) -> bool) {
    if touched(HEADER) {
        draw_analyser_keys(scene, view);
    }
    if touched(PLOT) {
        draw_plot(scene, view);
    }
    if touched(METERS) {
        draw_meters(scene, view);
    }
    if touched(OUTPUT) {
        draw_output(scene, view);
    }
    for band in (0..BANDS).filter(|&band| touched(card(band))) {
        draw_band(scene, view, band);
    }
}

/// The whole dB the autogain key shows, or nothing while autogain is off.
fn shown_autogain(values: &[f32; PARAM_COUNT], db: f32) -> Option<i32> {
    (values[AUTOGAIN_INDEX] > 0.5).then(|| db.round() as i32)
}

/// A key that is on or off.
fn draw_toggle(scene: &mut Scene, view: &View, param: usize, label: &str, lit: u32) {
    let place = &view.place;
    let key = control_rect(param);
    let control = view.controls.for_param(param);
    let hover = control.is_some_and(|c| c.hover());
    if view.values[param] > 0.5 {
        round(scene, place, key, 9.0, rgb(lit), rgb(lit).darker(0.12));
        text(scene, place, label, key.cx(), key.cy(), 10.0, rgb(DARK_INK), true);
    } else {
        round(scene, place, key, 9.0, rgb(WELL), rgb(WELL));
        outline(scene, place, key, 9.0, rgb(if hover { WELL_HOVER } else { WELL_EDGE }), 1.0);
        text(scene, place, label, key.cx(), key.cy(), 10.0, rgb(if hover { INK } else { MUTED }), true);
    }
    if view.keys_active && control.is_some_and(|c| c.focused()) {
        focus_ring(scene, place, key, 9.0);
    }
}

fn draw_analyser_keys(scene: &mut Scene, view: &View) {
    let place = &view.place;
    // A changing readout is in whole dB, and -0 reads 0.
    let autogain = match view.auto {
        Some(0) => "AUTOGAIN  0 dB".to_string(),
        Some(db) => format!("AUTOGAIN  {db:+} dB"),
        None => "AUTOGAIN".to_string(),
    };
    draw_toggle(scene, view, AUTOGAIN_INDEX, &autogain, ACCENT);
    draw_toggle(scene, view, DELTA_INDEX, "DELTA", AMBER);
    for (index, (mode, label)) in MODES.into_iter().enumerate() {
        let key = analyser_key(index);
        let inner = Rect { x: key.x + 3.0, y: key.y + 3.0, w: key.w - 6.0, h: key.h - 6.0 };
        let color = if mode == view.mode {
            round(scene, place, inner, 6.0, rgb(RAISED), rgb(RAISED));
            rgb(if mode == SpectrumMode::Off { MUTED } else { ACCENT })
        } else if view.hover_key == Some(index) {
            rgb(INK)
        } else {
            rgb(FAINT)
        };
        text(scene, place, label, key.cx(), key.cy(), 10.0, color, true);
    }
}

fn draw_plot(scene: &mut Scene, view: &View) {
    let place = &view.place;
    let ground = rgb(PLOT_GROUND);
    scene.clip_round(device(place, PLOT), ds(place, 14.0));
    let xs: [f32; STEPS + 1] = std::array::from_fn(|step| GRAPH.x + GRAPH.w * step as f32 / STEPS as f32);

    if view.mode != SpectrumMode::Off {
        // Columns sit between the curve points, so a trace is drawn through their middles.
        let trace = |columns: &[f32]| -> [f32; STEPS + 1] {
            std::array::from_fn(|step| {
                let (a, b) = (columns[step.saturating_sub(1)], columns[step.min(STEPS - 1)]);
                spectrum_y((a + b) * 0.5)
            })
        };
        let ramp = |t: f32| {
            let at = t.clamp(0.0, 1.0) * (SPECTRUM_RANGE.len() - 1) as f32;
            let index = (at as usize).min(SPECTRUM_RANGE.len() - 2);
            rgb(SPECTRUM_RANGE[index]).mix(rgb(SPECTRUM_RANGE[index + 1]), at - index as f32)
        };
        let post = trace(view.post);
        area(scene, place, view.scale, &post, GRAPH.bottom(), |t| ramp(t).with_alpha(0.22));
        let pre: Vec<(f32, f32)> = xs.iter().copied().zip(trace(view.pre)).collect();
        curve(scene, place, &pre, rgb(FAINT).mix(ground, 0.25), 1.0);
        // The output line takes its colour piece by piece along the range.
        for (piece, points) in xs.iter().copied().zip(post).collect::<Vec<_>>().chunks(9).enumerate() {
            let t = (piece * 9) as f32 / STEPS as f32;
            let mut points = points.to_vec();
            if let Some(next) = ((piece + 1) * 9 <= STEPS).then(|| (xs[(piece + 1) * 9], post[(piece + 1) * 9])) {
                points.push(next);
            }
            curve(scene, place, &points, ramp(t).mix(ground, 0.15), 1.4);
        }
    }

    // Each band's own shape, the hot one on top.
    let zero = gain_y(0.0);
    let mut order: Vec<usize> = (0..BANDS).filter(|&band| !view.curves.flat[band]).collect();
    order.sort_by_key(|&band| view.hot == Some(band));
    for band in order {
        let hot = view.hot == Some(band);
        let color = band_color(band);
        let ys: [f32; STEPS + 1] = std::array::from_fn(|step| gain_y(view.curves.band[band][step]));
        area(scene, place, view.scale, &ys, zero, |_| color.with_alpha(if hot { 0.26 } else { 0.11 }));
        // The line is drawn only where the band does something: along 0 dB it would hide the grid.
        let acts = |step: usize| view.curves.band[band][step].abs() >= 0.1;
        let (ink, width) = (color.mix(ground, if hot { 0.0 } else { 0.45 }), if hot { 1.6 } else { 1.2 });
        let mut run: Vec<(f32, f32)> = Vec::new();
        for step in 0..=STEPS + 1 {
            let on = step <= STEPS && (acts(step) || (step > 0 && acts(step - 1)) || (step < STEPS && acts(step + 1)));
            if on {
                run.push((xs[step], ys[step]));
            } else {
                curve(scene, place, &run, ink, width);
                run.clear();
            }
        }
    }

    let sum: Vec<(f32, f32)> = xs.iter().copied().zip(view.curves.sum.map(gain_y)).collect();
    curve(scene, place, &sum, rgb(CURVE), 2.2);

    for band in 0..BANDS {
        let (x, y) = node_position(view.values, view.curves, band);
        let color = band_color(band);
        if view.hot == Some(band) {
            rule(scene, place, x, y, x, zero, color.with_alpha(0.45), 1.0);
            circle(scene, place, x, y, 20.0, color.with_alpha(0.22));
            ring(scene, place, x, y, 15.0, color, 1.6);
        } else {
            circle(scene, place, x, y, 16.0, color.with_alpha(0.14));
            ring(scene, place, x, y, 13.5, color.with_alpha(0.5), 1.2);
        }
        circle(scene, place, x, y, NODE_RADIUS, color);
        text(scene, place, format!("{}", band + 1), x, y, 12.0, rgb(DARK_INK), true);
    }
    if let Some(band) = view.tagged {
        draw_tag(scene, view, band);
    }
    if view.values[DELTA_INDEX] > 0.5 {
        // Delta changes what is heard, so the plot says so for as long as it is on.
        let label = "DELTA  \u{b7}  you hear only what the equaliser changes";
        let plate = Rect { x: GRAPH.x + 8.0, y: GRAPH.y + 8.0, w: type_metrics::width(label, 10.5) + 20.0, h: 22.0 };
        round(scene, place, plate, 7.0, rgb(AMBER), rgb(AMBER));
        text(scene, place, label, plate.cx(), plate.cy(), 10.5, rgb(DARK_INK), true);
    }
    scene.pop_clip();
}

/// The values of a node, on a plate beside it.
fn draw_tag(scene: &mut Scene, view: &View, band: usize) {
    let place = &view.place;
    let (x, y) = node_position(view.values, view.curves, band);
    let kind = kind_of(view.values, band);
    let freq = freq_label(view.values[freq_index(band)]);
    let q = format!("Q {:.2}", view.values[q_index(band)]);
    let label = if is_pass(kind) {
        format!("{freq}   {q}")
    } else {
        format!("{freq}   {}   {q}", gain_label(view.values[gain_index(band)]))
    };
    let w = type_metrics::width(&label, 11.0) + 20.0;
    let left = (x - w * 0.5).clamp(GRAPH.x, GRAPH.right() - w);
    // Above the node, or below it near the top of the graph.
    let top = if y - 48.0 < PLOT.y + 6.0 { y + 24.0 } else { y - 48.0 };
    let plate = Rect { x: left, y: top, w, h: 22.0 };
    round(scene, place, plate, 7.0, rgb(PANEL), rgb(PANEL));
    outline(scene, place, plate, 7.0, band_color(band).mix(rgb(PANEL), 0.35), 1.0);
    text(scene, place, label, plate.cx(), plate.cy(), 11.0, rgb(INK), true);
}

fn draw_meters(scene: &mut Scene, view: &View) {
    let place = &view.place;
    for (pair, cx) in meter_centres().into_iter().enumerate() {
        let readings = [view.meters[pair * 2], view.meters[pair * 2 + 1]];
        // The number is the highest peak since the meters were clicked. It does not fall.
        let held = view.held[pair];
        let (label, color) = if held <= METER_BOTTOM_DB {
            ("-\u{221e}".to_string(), rgb(FAINT))
        } else if held > 0.0 {
            (format!("+{held:.1}"), rgb(CLIP_RED))
        } else {
            (format!("{:.1}", shown(held)), rgb(INK))
        };
        text(scene, place, label, cx, 93.0, 13.0, color, true);
        for (left, reading) in meter_lefts(cx).into_iter().zip(readings) {
            let track = Rect { x: left, y: METER_TRACK_Y, w: METER_BAR_W, h: METER_TRACK_H };
            scene.clip_round(device(place, track), ds(place, 4.0));
            if reading.level_db > METER_BOTTOM_DB {
                let top = meter_y(reading.level_db);
                let lit = Rect { x: left, y: top, w: METER_BAR_W, h: track.bottom() - top };
                scene.clip_round(device(place, lit), 0.0);
                meter_zones(scene, place, left, 1.0);
                scene.pop_clip();
            }
            if reading.hold_db > METER_BOTTOM_DB + 0.5 {
                let color = if reading.hold_db > 0.0 { rgb(CLIP_RED) } else { rgb(INK) };
                let mark = Rect { x: left, y: meter_y(reading.hold_db) - 1.0, w: METER_BAR_W, h: 2.0 };
                scene.fill_rect(device(place, mark), color, color, true);
            }
            scene.pop_clip();
        }
    }
}

/// A value box: the name on the left, the value on the right, and a bar along the bottom that
/// shows where the value sits in its range. `centre` draws the bar from the middle, for gain.
#[allow(clippy::too_many_arguments, reason = "a drawing primitive: every argument is one plain value of the shape")]
fn draw_value(scene: &mut Scene, view: &View, param: usize, name: &str, label: String, color: Color, live: bool, centre: bool) {
    let place = &view.place;
    let slot = control_rect(param);
    let control = view.controls.for_param(param);
    let (hover, pressed) = control.map_or((false, false), |c| (c.hover(), c.pressed()));
    round(scene, place, slot, 8.0, rgb(WELL), rgb(WELL));
    let edge = if pressed { color.mix(rgb(WELL), 0.3) } else { rgb(if hover { WELL_HOVER } else { WELL_EDGE }) };
    outline(scene, place, slot, 8.0, edge, 1.0);
    text(scene, place, name, slot.x + 9.0, slot.cy() - 1.0, 10.0, rgb(if live { MUTED } else { FAINT }), false);
    text_right(scene, place, &label, slot.right() - 9.0, slot.cy() - 1.0, 12.5, rgb(if live { INK } else { FAINT }));
    let bar = Rect { x: slot.x + 9.0, y: slot.bottom() - 5.0, w: slot.w - 18.0, h: 2.0 };
    scene.fill_rect(device(place, bar), rgba(INK, 0.07), rgba(INK, 0.07), true);
    if live {
        let t = PARAMS[param].to_normalized(view.values[param]).clamp(0.0, 1.0);
        let (from, to) = if centre { (t.min(0.5), t.max(0.5)) } else { (0.0, t) };
        let fill = Rect { x: bar.x + bar.w * from, y: bar.y, w: bar.w * (to - from), h: bar.h };
        if fill.w > 0.25 {
            scene.fill_rect(device(place, fill), color, color, true);
        }
    }
    if view.keys_active && control.is_some_and(|c| c.focused()) {
        focus_ring(scene, place, slot, 8.0);
    }
}

fn focus_ring(scene: &mut Scene, place: &Place, rect: Rect, radius: f32) {
    let ring = Rect { x: rect.x - 2.0, y: rect.y - 2.0, w: rect.w + 4.0, h: rect.h + 4.0 };
    outline(scene, place, ring, radius + 2.0, rgb(ACCENT_DEEP), 1.5);
}

const PHASE_NAMES: [&str; 3] = ["Minimum", "Linear", "Analog ZL"];

/// Output trim and the phase mode, under the meters.
fn draw_output(scene: &mut Scene, view: &View) {
    let place = &view.place;
    let trim = view.values[TRIM_INDEX];
    draw_value(scene, view, TRIM_INDEX, "TRIM", gain_label(trim), rgb(ACCENT), true, true);

    round(scene, place, PHASE_KEYS, 9.0, rgb(WELL), rgb(WELL));
    let control = view.controls.for_param(PHASE_INDEX);
    let hover = control.is_some_and(|c| c.hover());
    outline(scene, place, PHASE_KEYS, 9.0, rgb(if hover { WELL_HOVER } else { WELL_EDGE }), 1.0);
    let selected = view.values[PHASE_INDEX].round().clamp(0.0, 2.0) as usize;
    let key_h = PHASE_KEYS.h / 3.0;
    for (mode, name) in PHASE_NAMES.into_iter().enumerate() {
        let key = Rect { x: PHASE_KEYS.x + 3.0, y: PHASE_KEYS.y + mode as f32 * key_h + 2.0, w: PHASE_KEYS.w - 6.0, h: key_h - 4.0 };
        if mode == selected {
            round(scene, place, key, 6.0, rgb(ACCENT), rgb(ACCENT_DEEP));
        }
        let color = rgb(if mode == selected { DARK_INK } else { MUTED });
        text(scene, place, name, key.cx(), key.cy(), 11.0, color, true);
    }
    if view.keys_active && control.is_some_and(|c| c.focused()) {
        focus_ring(scene, place, PHASE_KEYS, 9.0);
    }
    let delay = if selected == 1 { format!("{LINEAR_LATENCY} samples") } else { "no latency".to_string() };
    text(scene, place, delay, OUTPUT.cx(), OUTPUT.bottom() - 15.0, 10.0, rgb(FAINT), true);
}

fn draw_band(scene: &mut Scene, view: &View, band: usize) {
    let place = &view.place;
    let card = card(band);
    let color = band_color(band);
    let kind = kind_of(view.values, band);
    let gain = view.values[gain_index(band)];
    if view.hot == Some(band) {
        outline(scene, place, card, 12.0, color.mix(rgb(PANEL), 0.35), 1.0);
    }
    text(scene, place, TYPE_CHOICES[kind], card.x + 36.0, card.y + 19.0, 11.5, rgb(INK), false);

    // Five keys, one per filter shape.
    let keys = control_rect(type_index(band));
    let control = view.controls.for_param(type_index(band));
    round(scene, place, keys, 8.0, rgb(WELL), rgb(WELL));
    let hover = control.is_some_and(|c| c.hover());
    outline(scene, place, keys, 8.0, rgb(if hover { WELL_HOVER } else { WELL_EDGE }), 1.0);
    let key_w = keys.w / 5.0;
    for shape in 0..5 {
        let cx = keys.x + (shape as f32 + 0.5) * key_w;
        let selected = shape == kind;
        if selected {
            let plate = Rect { x: cx - key_w * 0.5 + 2.0, y: keys.y + 2.0, w: key_w - 4.0, h: keys.h - 4.0 };
            round(scene, place, plate, 6.0, rgb(RAISED), rgb(RAISED));
        }
        // The selected shape dips when the band cuts.
        let sign = if selected && gain < 0.0 { -1.0 } else { 1.0 };
        let ink = if selected { color } else { rgb(FAINT) };
        stroke_shape(scene, place, shape, sign, cx, keys.cy(), 14.0, 9.0, ink, 1.5);
    }
    if view.keys_active && control.is_some_and(|c| c.focused()) {
        focus_ring(scene, place, keys, 8.0);
    }

    let pass = is_pass(kind);
    draw_value(scene, view, freq_index(band), "FREQ", freq_label(view.values[freq_index(band)]), color, true, false);
    // A pass filter ignores gain, so that box is dimmed.
    draw_value(scene, view, gain_index(band), "GAIN", gain_label(gain), color, !pass, true);
    draw_value(scene, view, q_index(band), "Q", format!("{:.2}", view.values[q_index(band)]), color, true, false);
}

/// Height of a filter shape at `u`, both in a unit box: `u` runs 0..1 left to right and the
/// result runs -1 (bottom) to 1 (top). `sign` is -1 when the band cuts, so a peak or shelf
/// symbol dips instead of rising.
fn shape_height(kind: usize, sign: f32, u: f32) -> f32 {
    let step = |u: f32| 1.0 / (1.0 + (-(u - 0.5) * 11.0).exp());
    let roll_off = |u: f32| {
        // Second-order high pass with its corner a third of the way across.
        let ratio = 2.0_f32.powf((u - 0.34) * 7.0);
        let db = 20.0 * (ratio * ratio / (1.0 + ratio.powi(4)).sqrt()).log10();
        0.55 + db.max(-26.0) / 26.0 * 1.45
    };
    match kind {
        1 => roll_off(u),
        2 => roll_off(1.0 - u),
        3 => sign * 0.62 * (1.0 - 2.0 * step(u)),
        4 => sign * 0.62 * (2.0 * step(u) - 1.0),
        _ => sign * (1.35 * (-((u - 0.5) / 0.17).powi(2)).exp() - 0.5),
    }
}

/// Strokes the symbol for a filter type, centred on (`cx`, `cy`) in a `w`×`h` box.
#[allow(clippy::too_many_arguments, reason = "a drawing primitive: every argument is one plain value of the shape")]
fn stroke_shape(scene: &mut Scene, place: &Place, kind: usize, sign: f32, cx: f32, cy: f32, w: f32, h: f32, color: Color, width: f32) {
    const POINTS: usize = 16;
    let points = (0..=POINTS)
        .map(|index| {
            let u = index as f32 / POINTS as f32;
            let v = shape_height(kind, sign, u).clamp(-1.0, 1.0);
            point(place, cx - w * 0.5 + u * w, cy - v * h * 0.5)
        })
        .collect();
    scene.stroke_poly(points, color, ds(place, width), false);
}

#[cfg(test)]
mod tests {
    use super::*;
    use openplugin::dri::SceneCanvas;

    fn pixels(scale: f32, paint: impl FnOnce(&mut Scene, &Place)) -> Vec<u32> {
        let mut canvas = SceneCanvas::new(DESIGN_W, DESIGN_H);
        canvas.set_background(PLOT_GROUND);
        let place = place_of(DESIGN_W, DESIGN_H);
        let frame = canvas.frame(scale, |list| {
            let mut scene = Scene::new();
            paint(&mut scene, &place);
            list.append(scene);
        });
        frame.pixels.to_vec()
    }

    /// The column fill has to look like the polygon it replaces, and leave no seam between columns.
    #[test]
    fn column_fill_matches_the_polygon() {
        let color = rgb(ACCENT).with_alpha(0.5);
        let base = gain_y(0.0);
        // A curve on both sides of the base line, with a steep part.
        let ys: [f32; STEPS + 1] = std::array::from_fn(|step| {
            let t = step as f32 / STEPS as f32;
            base - 110.0 * (t * 9.0).sin() * (1.0 - t) - 30.0 * (t * 40.0).sin() * t
        });
        for scale in [1.0f32, 2.0] {
            let columns = pixels(scale, |scene, place| area(scene, place, scale, &ys, base, |_| color));
            let polygon = pixels(scale, |scene, place| {
                let mut points: Vec<Point> = (0..=STEPS).map(|step| point(place, GRAPH.x + GRAPH.w * step as f32 / STEPS as f32, ys[step])).collect();
                points.push(point(place, GRAPH.right(), base));
                points.push(point(place, GRAPH.x, base));
                scene.fill_poly(points, color, color);
            });
            let channels = |pixel: u32| [(pixel >> 16) & 255, (pixel >> 8) & 255, pixel & 255].map(|c| c as f64);
            let total: f64 = columns.iter().zip(&polygon).map(|(a, b)| channels(*a).iter().zip(channels(*b)).map(|(x, y)| (x - y).abs()).sum::<f64>()).sum();
            let mean = total / (columns.len() * 3) as f64;
            assert!(mean < 0.5, "scale {scale}: the column fill differs from the polygon by {mean:.3} per channel");
        }

        // A flat band: every pixel of a row inside it is the same, so no column shows.
        for scale in [1.0f32, 1.5, 2.0] {
            let flat = [base - 60.0; STEPS + 1];
            let frame = pixels(scale, |scene, place| area(scene, place, scale, &flat, base, |_| color));
            let width = (DESIGN_W * scale).round() as usize;
            let row = ((base - 30.0) * scale) as usize;
            let (from, to) = (((GRAPH.x + 4.0) * scale) as usize, ((GRAPH.right() - 4.0) * scale) as usize);
            let line = &frame[row * width + from..row * width + to];
            assert!(line.iter().all(|pixel| *pixel == line[0]), "scale {scale}: a seam shows in a flat band");
            assert_ne!(line[0] & 0xffffff, PLOT_GROUND, "the band is filled");
        }
    }
}
