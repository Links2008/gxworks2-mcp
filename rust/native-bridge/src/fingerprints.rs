pub(crate) const GX_WORKS2_VERSION: &str = "1.620.0.1";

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
