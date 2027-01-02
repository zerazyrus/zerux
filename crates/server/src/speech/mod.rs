//! Voice: writing down what the user says, with a model on this computer or a cloud service.

mod catalog;
mod child;
mod cleanup;
mod cloud;
mod fillers;
pub mod routes;
mod service;
mod sign_in;
mod socket;
mod sound;
mod store;
mod words;

pub use cloud::Cloud;
pub use service::{Speech, serve};
pub use sign_in::SignIns;
pub use socket::upgrade;
pub use sound::decodes_m4a;
