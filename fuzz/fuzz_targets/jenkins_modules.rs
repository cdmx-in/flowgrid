// The Jenkins reader's own files, shared by the two Jenkins targets. Not a target itself.
#[path = "../../src/jenkins/analyze.rs"]
pub mod analyze;
#[path = "../../src/jenkins/declarative.rs"]
pub mod declarative;
#[path = "../../src/jenkins/draft.rs"]
pub mod draft;
#[path = "../../src/jenkins/findings.rs"]
pub mod findings;
#[path = "../../src/jenkins/groovy.rs"]
pub mod groovy;
#[path = "../../src/jenkins/scan.rs"]
pub mod scan;
#[path = "../../src/jenkins/xml.rs"]
pub mod xml;
