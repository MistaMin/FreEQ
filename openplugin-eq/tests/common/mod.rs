//! A plugin and its editor, joined the way a host joins them: the editor's gestures set the
//! plugin's parameters, and every gesture is kept for the test to read.
#![allow(dead_code)]

use std::cell::RefCell;
use std::rc::Rc;

use openplugin::core::editor::Gesture;
use openplugin::core::{Editor, EditorHost};
use openplugin::prelude::{ChannelsMut, Plugin};
use openplugin_eq::params::PARAMS;
use openplugin_eq::{EqPlugin, FreEqEditor};

pub struct Rig {
    pub plugin: Rc<RefCell<EqPlugin>>,
    pub editor: FreEqEditor,
    pub gestures: Rc<RefCell<Vec<Gesture>>>,
    clock: usize,
}

impl Rig {
    pub fn new() -> Self {
        Self::at(48000.0)
    }

    pub fn at(sample_rate: f32) -> Self {
        let mut plugin = EqPlugin::offline();
        plugin.prepare(sample_rate, 512, 2);
        let shared = plugin.shared();
        let plugin = Rc::new(RefCell::new(plugin));
        let gestures = Rc::new(RefCell::new(Vec::new()));
        let (sink, log) = (plugin.clone(), gestures.clone());
        let host = EditorHost::new(move |gesture| {
            if let Gesture::Perform(index, value) = gesture {
                sink.borrow_mut().set_param(PARAMS[index as usize].id, value);
            }
            log.borrow_mut().push(gesture);
        });
        let mut editor = FreEqEditor::new(host);
        editor.bind(Some(shared));
        Self { plugin, editor, gestures, clock: 0 }
    }

    pub fn param(&self, id: &str) -> f32 {
        self.plugin.borrow().param(id).unwrap()
    }

    /// Sets a parameter the way a host does: on the plugin, then told to the editor.
    pub fn host_sets(&mut self, id: &str, value: f32) {
        let index = PARAMS.iter().position(|param| param.id == id).unwrap();
        self.plugin.borrow_mut().set_param(id, value);
        self.editor.param_changed(index, self.param(id));
    }

    /// Eight blocks of a sine through the plugin, then one editor tick.
    pub fn feed(&mut self, step: f32) {
        let mut io = vec![vec![0.0_f32; 512]; 2];
        for _ in 0..8 {
            for sample in io[0].iter_mut() {
                self.clock += 1;
                *sample = (self.clock as f32 * step).sin() * 0.25;
            }
            io[1] = io[0].clone();
            self.plugin.borrow_mut().process(&mut ChannelsMut::new(&mut io), 512);
        }
        self.editor.tick(1.0 / 30.0);
    }

    /// `blocks` blocks of 512 samples, made by `signal` from the sample's number, then one tick of `dt`.
    pub fn feed_with(&mut self, blocks: usize, dt: f32, signal: impl Fn(usize) -> (f32, f32)) {
        let mut io = vec![vec![0.0_f32; 512]; 2];
        for _ in 0..blocks {
            let (left, right) = io.split_at_mut(1);
            for (l, r) in left[0].iter_mut().zip(right[0].iter_mut()) {
                self.clock += 1;
                (*l, *r) = signal(self.clock);
            }
            self.plugin.borrow_mut().process(&mut ChannelsMut::new(&mut io), 512);
        }
        self.editor.tick(dt);
    }

    /// Every word the editor draws, one per line.
    pub fn words(&mut self) -> String {
        let mut words = String::new();
        for cmd in &self.editor.scene().cmds {
            if let openplugin::dri::goodlookindri::scene::Cmd::Text { text, .. } = cmd {
                words.push_str(text);
                words.push('\n');
            }
        }
        words
    }

    pub fn click(&mut self, x: f32, y: f32) {
        self.editor.mouse_down(x, y, 1);
        self.editor.mouse_up(x, y);
    }

    pub fn drag(&mut self, from: (f32, f32), to: (f32, f32)) {
        self.editor.mouse_down(from.0, from.1, 1);
        self.editor.mouse_move((from.0 + to.0) * 0.5, (from.1 + to.1) * 0.5);
        self.editor.mouse_move(to.0, to.1);
        self.editor.mouse_up(to.0, to.1);
    }

    /// The middle of key `key` of `keys` in a key bank at `bounds`.
    pub fn key(bounds: (f32, f32, f32, f32), key: usize, keys: usize, vertical: bool) -> (f32, f32) {
        let (x, y, w, h) = bounds;
        let t = (key as f32 + 0.5) / keys as f32;
        if vertical { (x + w * 0.5, y + h * t) } else { (x + w * t, y + h * 0.5) }
    }
}

pub fn middle(bounds: (f32, f32, f32, f32)) -> (f32, f32) {
    (bounds.0 + bounds.2 * 0.5, bounds.1 + bounds.3 * 0.5)
}

/// Every begin has its end, in order, per parameter.
pub fn gestures_are_whole(gestures: &[Gesture]) -> bool {
    let mut open = Vec::new();
    for gesture in gestures {
        match *gesture {
            Gesture::Begin(index) => {
                if open.contains(&index) {
                    return false;
                }
                open.push(index);
            }
            Gesture::Perform(index, value) => {
                if !open.contains(&index) || !value.is_finite() {
                    return false;
                }
            }
            Gesture::End(index) => {
                let Some(at) = open.iter().position(|&held| held == index) else { return false };
                open.remove(at);
            }
            _ => {}
        }
    }
    open.is_empty()
}
