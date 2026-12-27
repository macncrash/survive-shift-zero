//! SURVIVE // SHIFT ZERO: wgpu factory survival with a web HUD.
//!
//! The simulation, renderer and input handling are shared. `app` hosts them in a native
//! window and `web_app` on a browser canvas.

pub mod gamepad;
pub mod input;
pub mod render;
pub mod scores;
pub mod sim;
pub mod types;

#[cfg(not(target_arch = "wasm32"))]
pub mod app;
#[cfg(not(target_arch = "wasm32"))]
pub mod audio;
#[cfg(target_arch = "wasm32")]
pub mod web_app;
