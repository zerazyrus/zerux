//! Voice: writing down what the user says and reading replies aloud, with a model on this computer
//! or a cloud service.

mod catalog;
mod child;
mod cleanup;
mod cloud;
mod cloud_voice;
mod fillers;
mod local_voice;
mod mp3;
mod readings;
pub mod routes;
mod service;
mod sign_in;
mod socket;
mod sound;
mod spoken;
mod store;
mod voices;
mod words;

pub use cloud::Cloud;
pub use local_voice::Voices;
pub use readings::Readings;
pub use service::{Speech, serve};
pub use sign_in::SignIns;
pub use socket::upgrade;
pub use sound::decodes_m4a;
