// SPDX-License-Identifier: MIT
// Copyright (c) 2026 Marcos Quirino Deida
//! Six-band EQ on OpenPlugin SDK. DSP is `dsp`, the plugin trait is `plugin`, the
//! GoodLookin DRI editor is `editor`.

pub mod dsp;
pub mod editor;
mod impulse;
pub mod params;
pub mod plugin;

pub use editor::{make_editor, FreEqEditor, SpectrumMode};
pub use plugin::EqPlugin;

openplugin_targets::export_clap!(EqPlugin, editor = make_editor);
openplugin_targets::export_lv2!(EqPlugin, editor = make_editor);
openplugin_targets::export_shell!(EqPlugin, editor = make_editor);
