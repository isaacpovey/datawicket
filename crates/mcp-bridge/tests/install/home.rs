use std::{
    fs::{self, Permissions},
    os::unix::fs::PermissionsExt,
    path::PathBuf,
};

use datawicket_mcp::{AgentProgram, Install, InstallError, Plan};
use tempfile::TempDir;

pub const BRIDGE: &str = "/Applications/Data Wicket.app/Contents/MacOS/datawicket-mcp";

/// A home folder of its own for each test.
pub struct Home(TempDir);

impl Home {
    pub fn new() -> Self {
        let home = TempDir::new().unwrap();
        Self(home)
    }

    pub fn path(&self, name: &str) -> PathBuf {
        self.0.path().join(name)
    }

    pub fn read(&self, name: &str) -> String {
        fs::read_to_string(self.path(name)).unwrap()
    }

    pub fn write(&self, (name, text): (&str, &str)) {
        let path = self.path(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    /// Writes down how it was called, and then does this.
    pub fn program(&self, script: &str) -> PathBuf {
        let path = self.path("agent");
        let script = format!("#!/bin/sh\necho \"$@\" >> \"$HOME/calls\"\n{script}\n");
        self.write(("agent", &script));
        fs::set_permissions(&path, Permissions::from_mode(0o755)).unwrap();
        path
    }

    pub fn install(&self, agent: AgentProgram) -> Install {
        Install {
            agent,
            bridge: BRIDGE.into(),
            home: self.0.path().to_owned(),
        }
    }

    pub fn plan(&self, agent: AgentProgram) -> Result<Plan, InstallError> {
        self.install(agent).plan()
    }

    /// What the user is asked to agree to.
    pub fn shown(&self, agent: AgentProgram) -> String {
        match self.plan(agent).unwrap() {
            Plan::AlreadyInstalled => panic!("nothing to do"),
            Plan::Change(change) => change.description,
        }
    }

    pub fn installs(&self, agent: AgentProgram) -> Result<(), InstallError> {
        match self.plan(agent)? {
            Plan::AlreadyInstalled => panic!("nothing to do"),
            Plan::Change(change) => change.apply(),
        }
    }

    pub fn has_nothing_to_do(&self, agent: AgentProgram) -> bool {
        matches!(self.plan(agent), Ok(Plan::AlreadyInstalled))
    }
}
