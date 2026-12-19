//! Business rules shared by the desktop and headless workbench.
//! Hosts own connection setup, credentials, user files and transport.
#![forbid(unsafe_code)]

pub mod db;
pub mod domain;
pub mod markdown;
pub mod records;
