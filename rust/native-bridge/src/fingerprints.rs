pub(crate) const GX_WORKS2_VERSION: &str = "1.620.0.1";

#[derive(Clone, Copy)]
pub(crate) struct VerifiedLibrary {
    pub path: &'static str,
    pub sha256: &'static str,
}

pub(crate) const FX_COMPILER: VerifiedLibrary = VerifiedLibrary {
    path: "Easysocket/CodeGenerator/ECCodeGeneratorFX2.dll",
    sha256: "7915fec25ecf9ab0a2a9ff7072ec23deb6187d83dbe86b885747ba29e4be99b8",
};
pub(crate) const WORKSPACE: VerifiedLibrary = VerifiedLibrary {
    path: "DNaviZero/DataAbsorber/DZDataABS_Workspace.dll",
    sha256: "820ec5587ac623fe688808cbe811a44247d73bda51fb4dae53dc75a1ad85e0a3",
};
pub(crate) const PROJECT_OPERATION: VerifiedLibrary = VerifiedLibrary {
    path: "DNaviZero/DataAbsorber/DZDataABS_ProjectOperation.dll",
    sha256: "7fc8b9e41c5741125a39b6cd208bfba07aba4da2909ca6b74e66d612a07e7d81",
};
pub(crate) const COMPILER_ADAPTER: VerifiedLibrary = VerifiedLibrary {
    path: "DNaviZero/DataAbsorber/DZDataABS_CompilerAdapter.dll",
    sha256: "2e837de5b23819f65e1f88815fe4d544cc37bc041d1275f1f421d6b1d0f90fad",
};

// Fixed role order shared by the read-only host and the isolated native process.
// An unknown tuple is never promoted by a version string or a client override.
pub(crate) const SIMPLIFIED_RESOURCE: VerifiedLibrary = VerifiedLibrary {
    path: "GPPW2/GD2_RC_936.dll",
    sha256: "77875058264f97c08e2c38d99343fa22164f3ef6858d7313facfb61eb53bb64b",
};

pub(crate) struct NativeProfile {
    pub id: &'static str,
    pub adapter: &'static str,
    pub workspace_version: &'static str,
    pub compiler_version: &'static str,
    pub libs: [VerifiedLibrary; 5],
    pub max_blocks: usize,
}
pub(crate) const PROFILES: &[NativeProfile] = &[NativeProfile {
    id: "gxw2-1620-fx1467",
    adapter: "fx-1620-x86",
    workspace_version: GX_WORKS2_VERSION,
    compiler_version: "14.67",
    libs: [
        FX_COMPILER,
        WORKSPACE,
        PROJECT_OPERATION,
        COMPILER_ADAPTER,
        SIMPLIFIED_RESOURCE,
    ],
    max_blocks: 6,
}];
pub(crate) fn matched(digests: &[&str]) -> Option<&'static NativeProfile> {
    let mut matches = PROFILES.iter().filter(|p| {
        p.libs
            .iter()
            .map(|lib| lib.sha256)
            .eq(digests.iter().copied())
    });
    let first = matches.next()?;
    matches.next().is_none().then_some(first)
}

#[cfg(windows)]
pub(crate) fn language_settings() -> (Option<u32>, Option<u32>, Option<u32>) {
    let app = winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER)
        .open_subkey(r"Software\MITSUBISHI\SWnDN-GPPW2\App")
        .ok();
    let read = |key: &str| app.as_ref().and_then(|k| k.get_value::<u32, _>(key).ok());
    (read("CodePage"), read("ProjectCodePage"), read("LocaleID"))
}
#[cfg(not(windows))]
pub(crate) fn language_settings() -> (Option<u32>, Option<u32>, Option<u32>) {
    (None, None, None)
}
pub(crate) fn direct_language(ui: Option<u32>, project: Option<u32>, locale: Option<u32>) -> bool {
    (ui, project, locale) == (Some(936), Some(936), Some(2052))
}
