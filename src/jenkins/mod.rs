//! Moving from Jenkins. A read-only client for the Jenkins API, a safe reader of what it
//! sends, and an honest analysis of each job with a draft `.millgate.yml` where a faithful
//! one exists. Nothing from Jenkins is ever executed: no Groovy, no plugin, no script.

pub mod analyze;
pub mod cli;
pub mod client;
pub mod declarative;
pub mod draft;
pub mod findings;
pub mod groovy;
pub mod migrate;
pub mod report;
pub mod scan;
pub mod xml;

#[cfg(test)]
mod golden_tests;

#[cfg(test)]
mod client_tests;
#[cfg(test)]
#[path = "../../tests/fake_jenkins/mod.rs"]
pub mod fake_jenkins;
