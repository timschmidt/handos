//! Programs and compilers that not every PC has.
use std::path::{Path, PathBuf};
use std::process::Command;

/// Is the program in the search path, or where the system keeps those of the administrator?
pub fn find(program: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let mut all = std::env::split_paths(&path).chain(["/usr/sbin", "/sbin"].map(Into::into));
    all.find(|d| d.join(program).is_file()).map(|d| d.join(program))
}

/// The folder of an installed toolchain.
pub fn toolchain(name: &str) -> Option<PathBuf> {
    let out = Command::new("rustup").args(["which", "--toolchain", name, "rustc"]).output().ok()?;
    let rustc = PathBuf::from(String::from_utf8(out.stdout).ok()?.trim());
    (out.status.success() && rustc.is_file()).then(|| rustc.ancestors().nth(2).map(Path::to_owned))?
}

/// The compiler for the device, and what else `espup` installs with it.
pub struct Xtensa {
    pub clang: PathBuf,
    pub tools: PathBuf,
}

impl Xtensa {
    pub const NAME: &str = "esp-1.100";

    /// Or what is missing.
    pub fn find() -> Result<Self, String> {
        let dir = toolchain(Self::NAME).ok_or(format!("the toolchain {} is not installed", Self::NAME))?;
        // One folder in between has the version for its name.
        let below = |first: &str, last: &str| {
            let versions = std::fs::read_dir(dir.join(first)).ok()?;
            versions.flatten().map(|e| e.path().join(last)).find(|p| p.is_dir())
        };
        let (Some(clang), Some(tools)) =
            (below("xtensa-esp32-elf-clang", "esp-clang/lib"), below("xtensa-esp-elf", "xtensa-esp-elf/bin"))
        else {
            return Err(format!("the toolchain {} lacks its C compiler or its linker", Self::NAME));
        };
        Ok(Self { clang, tools })
    }

    pub fn objdump(&self) -> PathBuf {
        self.tools.join("xtensa-esp32s3-elf-objdump")
    }

    pub fn objcopy(&self) -> PathBuf {
        self.tools.join("xtensa-esp32s3-elf-objcopy")
    }

    /// The variables that `espup` would have the user set.
    pub fn set<'c>(&self, c: &'c mut Command) -> &'c mut Command {
        let old = std::env::var_os("PATH").unwrap_or_default();
        let all = std::iter::once(self.tools.clone()).chain(std::env::split_paths(&old));
        let path = std::env::join_paths(all).unwrap_or(old.clone());
        c.env("PATH", path).env("LIBCLANG_PATH", &self.clang)
    }
}
