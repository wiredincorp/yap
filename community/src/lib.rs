//! Community presets: vocal chains people share with each other.
//!
//! [`package`] is what is shared and the checks it has to pass. The app runs
//! them on everything it gets, and the service on everything it is given, so
//! neither trusts the other. [`service`] is the API with all its rules, kept in
//! memory: the app talks to it as it would to a server, and nothing leaves the
//! PC. [`demo`] fills it. No part of this opens a file, a page or a program.

pub mod demo;
pub mod package;
pub mod rules;
pub mod service;
