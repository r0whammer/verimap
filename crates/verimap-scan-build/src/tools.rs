//! The outside tools: where they come from, their hashes, and fetching them.

use std::cell::RefCell;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::files;
use crate::problem::Problem;
use crate::run::{Call, Watch};
use crate::stage::Stages;

/// A download at a fixed version.
#[derive(Debug, Clone, Serialize)]
pub struct Pack {
    /// Folder it is kept in.
    #[serde(skip)]
    pub folder: &'static str,
    /// Name and version for people.
    pub name: &'static str,
    /// Its licence.
    pub licence: &'static str,
    /// Where it comes from.
    pub url: &'static str,
    /// Hash of the download.
    pub sha256: &'static str,
    /// Size of the download.
    #[serde(skip)]
    pub bytes: u64,
    /// The file to use, relative to its folder. If the download is not an
    /// archive, this is its name.
    #[serde(skip)]
    pub file: &'static str,
    /// Whether it is a zip archive.
    #[serde(skip)]
    pub archive: bool,
}

/// Everything the command may fetch.
#[derive(Debug, Clone)]
pub struct Packs {
    /// Reads videos.
    pub ffmpeg: Pack,
    /// Finds camera positions.
    pub colmap: Pack,
    /// Builds the 3D scan.
    pub spirula: Pack,
    /// Finds places seen before, for the simple method.
    pub simple_places: Pack,
    /// The same for the learned method.
    pub learned_places: Pack,
    /// Finds points with a learned model.
    pub learned_points: Pack,
    /// Matches those points.
    pub learned_matcher: Pack,
    /// Libraries that the learned models need on an NVIDIA card.
    pub nvidia: Vec<Pack>,
}

const NVIDIA: &str = "NVIDIA's own (proprietary)";

/// The downloads that docs/scan-tools.md lists. Checked on 2026-12-24.
pub fn pinned() -> Packs {
    let model = |folder, name, licence, url: &'static str, sha256, bytes| Pack {
        folder,
        name,
        licence,
        url,
        sha256,
        bytes,
        file: url.rsplit('/').next().unwrap_or_default(),
        archive: false,
    };
    let nvidia = |folder, name, url, sha256, bytes| Pack {
        folder,
        name,
        licence: NVIDIA,
        url,
        sha256,
        bytes,
        file: "nvidia",
        archive: true,
    };
    Packs {
        ffmpeg: Pack {
            folder: "ffmpeg-9.1",
            name: "ffmpeg 9.1 (essentials build by gyan.dev)",
            licence: "GPL-3.0",
            url: "https://github.com/GyanD/codexffmpeg/releases/download/9.1/ffmpeg-9.1-essentials_build.zip",
            sha256: "b9bbbb3acece000cbeec994f856649354e52c773807841e78908374b24d658fd",
            bytes: 119_467_219,
            file: "ffmpeg-9.1-essentials_build/bin/ffmpeg.exe",
            archive: true,
        },
        colmap: Pack {
            folder: "colmap-4.2.1",
            name: "COLMAP 4.2.1 (CUDA build)",
            licence: "BSD-3-Clause",
            url: "https://github.com/colmap/colmap/releases/download/4.2.1/colmap-x64-windows-cuda.zip",
            sha256: "e9c5cbd84c2ea986d2e970a2473fc2d2e6b34a2cdcf5d3df2765c319a63af881",
            bytes: 414_666_626,
            file: "bin/colmap.exe",
            archive: true,
        },
        spirula: Pack {
            folder: "spirula-2026.12.15",
            name: "Spirula Studio 2026.12.15 (Vulkan build)",
            licence: "GPL-3.0",
            url: "https://github.com/harry7557558/spirula-studio/releases/download/v2026.12.15/spirula-2026.12.15-windows-vulkan-x86_64.zip",
            sha256: "b349c697a4e3e460318e24e69e614f0625b1d21263136c69094ee14020ae6e23",
            bytes: 89_174_952,
            file: "spirula.exe",
            archive: true,
        },
        simple_places: model(
            "places-sift",
            "COLMAP's place vocabulary for SIFT",
            "BSD-3-Clause",
            "https://github.com/colmap/colmap/releases/download/3.11.1/vocab_tree_faiss_flickr100K_words256K.bin",
            "96ca8ec8ea60b1f73465aaf2c401fd3b3ca75cdba2d3c50d6a2f6f760f275ddc",
            72_412_636,
        ),
        learned_places: model(
            "places-aliked",
            "COLMAP's place vocabulary for ALIKED",
            "BSD-3-Clause",
            "https://github.com/colmap/colmap/releases/download/3.13.0/vocab_tree_faiss_flickr100K_words64K_aliked_n16rot.bin",
            "8b2f9bdc44ca7204d8543bb3adab4c03ba9336c84ef41220b5007991036f075e",
            18_764_565,
        ),
        learned_points: model(
            "aliked-n16rot",
            "ALIKED (n16rot)",
            "BSD-3-Clause",
            "https://github.com/colmap/colmap/releases/download/3.13.0/aliked-n16rot.onnx",
            "39c423d0a6f03d39ec89d3d1d61853765c2fb6a8b8381376c703e5758778a547",
            2_997_054,
        ),
        learned_matcher: model(
            "aliked-lightglue",
            "LightGlue for ALIKED",
            "Apache-2.0",
            "https://github.com/colmap/colmap/releases/download/3.13.0/aliked-lightglue.onnx",
            "b9a5de7204648b18a8cf5dcac819f9d30de1a5961ef03756803c8b86c2dceb8d",
            45_804_950,
        ),
        nvidia: vec![
            nvidia(
                "nvidia-cublas-12.9.2.10",
                "NVIDIA cuBLAS 12.9.2.10",
                "https://files.pythonhosted.org/packages/20/e2/fc9a0e985249d873150276d5afb02e39a66817fedbf1a385724393e505ed/nvidia_cublas_cu12-12.9.2.10-py3-none-win_amd64.whl",
                "623f43027d40d44ceadf0043f002bd25cf353e8f13ce90b9a87057019f560661",
                553_162_896,
            ),
            nvidia(
                "nvidia-cudnn-9.29.0.40",
                "NVIDIA cuDNN 9.29.0.40",
                "https://files.pythonhosted.org/packages/3e/fe/ed733d2337cdde5af83f6520778c90d5fe6bd5e5cbca16e368e8392ae5f8/nvidia_cudnn_cu12-9.29.0.40-py3-none-win_amd64.whl",
                "69e3b98a4307d9981cdb9503e252a9c7d1d760ded838b5728db98b714ba97088",
                698_319_054,
            ),
            nvidia(
                "nvidia-cufft-11.4.1.4",
                "NVIDIA cuFFT 11.4.1.4",
                "https://files.pythonhosted.org/packages/20/ee/29955203338515b940bd4f60ffdbc073428f25ef9bfbce44c9a066aedc5c/nvidia_cufft_cu12-11.4.1.4-py3-none-win_amd64.whl",
                "8e5bfaac795e93f80611f807d42844e8e27e340e0cde270dcb6c65386d795b80",
                200_067_309,
            ),
            nvidia(
                "nvidia-cuda-runtime-12.9.79",
                "NVIDIA CUDA runtime 12.9.79",
                "https://files.pythonhosted.org/packages/59/df/e7c3a360be4f7b93cee39271b792669baeb3846c58a4df6dfcf187a7ffab/nvidia_cuda_runtime_cu12-12.9.79-py3-none-win_amd64.whl",
                "8e018af8fa02363876860388bd10ccb89eb9ab8fb0aa749aaf58430a9f7c4891",
                3_591_604,
            ),
        ],
    }
}

/// Fetches tools into one folder and hands them out.
pub struct Toolbox<'a> {
    /// What it may fetch.
    pub packs: Packs,
    /// Windows' own `curl.exe`.
    pub curl: PathBuf,
    /// Windows' own `tar.exe`.
    pub tar: PathBuf,
    /// Limits for fetching. Its folder is where the tools are kept.
    pub watch: Watch<'a>,
    /// What was handed out, for the report.
    pub used: RefCell<Vec<Pack>>,
}

impl Toolbox<'_> {
    /// The path of a tool that is exactly the pinned one. Fetches it if it is
    /// not there or was changed since it was unpacked.
    pub fn get(&self, pack: &Pack) -> Result<PathBuf, Problem> {
        let quiet = Stages::new(self.watch.folder, &|_| {}, "");
        let done = quiet.run(pack.folder, &[pack.sha256], |place| {
            (self.watch.say)(&format!(
                "      Fetching {} once, {} MB, licence: {}",
                pack.name,
                pack.bytes.div_ceil(1_000_000),
                pack.licence
            ));
            let name = if pack.archive {
                "download.zip"
            } else {
                pack.file
            };
            let file = place.folder.join(name);
            self.download(pack, &place.arg(name), place.folder.join("curl.log"))?;
            let found = files::hash(&file)?;
            if found != pack.sha256 {
                files::remove(&place.folder)?;
                return Err(Problem::WrongHash {
                    name: pack.name.into(),
                    expected: pack.sha256.into(),
                    found,
                });
            }
            if pack.archive {
                let args = ["-xf", &place.arg(name), "-C", &place.arg("")];
                self.watch.run(&Call {
                    tool: "tar",
                    program: &self.tar,
                    args: args.map(OsString::from).into(),
                    folder: self.watch.folder,
                    log: place.folder.join("tar.log"),
                    libraries: &[],
                })?;
                files::remove(&file)?;
            }
            Ok(())
        })?;
        let mut used = self.used.borrow_mut();
        used.retain(|other| other.folder != pack.folder);
        used.push(pack.clone());
        Ok(done.folder.join(pack.file))
    }

    fn download(&self, pack: &Pack, to: &str, log: PathBuf) -> Result<(), Problem> {
        let most = pack.bytes.to_string();
        let args = [
            // First, so that no settings file of the user changes the rest.
            "--disable",
            "--fail",
            "--silent",
            "--show-error",
            "--location",
            "--proto",
            "=https",
            "--max-filesize",
            &most,
            "--connect-timeout",
            "30",
            "--speed-limit",
            "1000",
            "--speed-time",
            "60",
            "--retry",
            "2",
            "--output",
            to,
            pack.url,
        ];
        let result = self.watch.run(&Call {
            tool: "curl",
            program: &self.curl,
            args: args.map(OsString::from).into(),
            folder: self.watch.folder,
            log,
            libraries: &[],
        });
        result.map_err(|problem| match problem {
            Problem::ToolFailed { detail, .. } => Problem::MissingTool {
                name: pack.name.into(),
                detail,
            },
            other => other,
        })
    }
}

/// The folders below `folder` that hold libraries.
pub fn library_folders(folder: &Path) -> Vec<PathBuf> {
    let files = files::under(folder).unwrap_or_default();
    let mut folders: Vec<_> = files
        .iter()
        .filter(|(path, _)| path.extension().is_some_and(|end| end == "dll"))
        .filter_map(|(path, _)| path.parent().map(Path::to_path_buf))
        .collect();
    folders.dedup();
    folders
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::support::{Temp, watch};
    use std::fs;

    /// A pretend download server and tool folder.
    struct Shop(Temp);

    impl Shop {
        fn new(name: &str) -> Shop {
            let temp = Temp::new(name);
            temp.write("server/tool.zip", "zip");
            temp.write("server/unpacked/bin/tool.exe", "MZ tool");
            temp.tool("server/curl", "copy tool.zip {--output}");
            temp.tool("server/tar", "copy unpacked {-C}");
            fs::create_dir(temp.path("tools")).unwrap();
            Shop(temp)
        }

        fn pack(&self, archive: bool) -> Pack {
            let hash = files::hash(&self.0.path("server/tool.zip")).unwrap();
            Pack {
                folder: "tool-1",
                name: "Tool 1",
                licence: "MIT",
                url: "https://example.org/tool.zip",
                sha256: hash.leak(),
                bytes: 3,
                file: if archive {
                    "bin/tool.exe"
                } else {
                    "model.onnx"
                },
                archive,
            }
        }

        fn get(&self, pack: &Pack) -> Result<PathBuf, Problem> {
            let program = |name: &str| {
                let path = self.0.path("server").join(name);
                path.with_extension(std::env::consts::EXE_EXTENSION)
            };
            let folder = self.0.path("tools");
            let toolbox = Toolbox {
                packs: pinned(),
                curl: program("curl"),
                tar: program("tar"),
                watch: watch(&folder, &|_| {}),
                used: RefCell::default(),
            };
            toolbox.get(pack)
        }

        fn calls(&self) -> String {
            fs::read_to_string(self.0.path("server/calls.txt")).unwrap_or_default()
        }
    }

    #[test]
    fn a_tool_is_fetched_once_and_again_after_it_changed() {
        let shop = Shop::new("fetch");
        let pack = shop.pack(true);
        let tool = shop.get(&pack).unwrap();
        assert_eq!(fs::read_to_string(&tool).unwrap(), "MZ tool");
        assert!(
            shop.calls()
                .contains("--output tool-1.part/download.zip https")
        );
        assert!(!shop.0.path("tools/tool-1/download.zip").exists());
        shop.get(&pack).unwrap();
        assert_eq!(shop.calls().lines().count(), 2, "{}", shop.calls());
        // Something deleted or changed the program.
        fs::write(&tool, "MZ evil").unwrap();
        shop.get(&pack).unwrap();
        assert_eq!(fs::read_to_string(&tool).unwrap(), "MZ tool");
        assert_eq!(shop.calls().lines().count(), 4);
    }

    #[test]
    fn a_plain_file_is_kept_as_it_is() {
        let shop = Shop::new("plain");
        let file = shop.get(&shop.pack(false)).unwrap();
        assert!(file.ends_with("tool-1/model.onnx"));
        assert_eq!(fs::read_to_string(file).unwrap(), "zip");
        assert!(!shop.calls().contains("tar"));
    }

    #[test]
    fn a_download_with_the_wrong_hash_is_deleted_and_never_unpacked() {
        let shop = Shop::new("wrong");
        let pack = shop.pack(true);
        shop.0.write("server/tool.zip", "zap");
        let error = shop.get(&pack).unwrap_err();
        assert!(matches!(error, Problem::WrongHash { .. }), "{error}");
        assert!(!shop.calls().contains("tar"));
        assert_eq!(files::size(&shop.0.path("tools")), 0);
    }

    #[test]
    fn a_tool_that_cannot_be_fetched_is_reported_as_missing() {
        let shop = Shop::new("offline");
        let pack = shop.pack(true);
        shop.0
            .tool("server/curl", "say Could not resolve host\nexit 6");
        let error = shop.get(&pack).unwrap_err().to_string();
        assert!(error.contains("Tool 1 is missing"), "{error}");
        assert!(error.contains("Could not resolve host"), "{error}");
        // Windows without curl.exe.
        let curl = shop.0.path("server/curl");
        files::remove(&curl.with_extension(std::env::consts::EXE_EXTENSION)).unwrap();
        let error = shop.get(&pack).unwrap_err();
        assert!(matches!(error, Problem::MissingTool { .. }), "{error}");
    }

    #[test]
    fn every_download_is_pinned() {
        let packs = pinned();
        let mut all = vec![
            packs.ffmpeg,
            packs.colmap,
            packs.spirula,
            packs.simple_places,
            packs.learned_places,
            packs.learned_points,
            packs.learned_matcher,
        ];
        all.extend(packs.nvidia);
        for pack in &all {
            assert!(pack.url.starts_with("https://"), "{}", pack.name);
            assert_eq!(pack.sha256.len(), 64, "{}", pack.name);
            assert!(pack.bytes > 0 && !pack.licence.is_empty(), "{}", pack.name);
        }
        let mut folders: Vec<_> = all.iter().map(|pack| pack.folder).collect();
        folders.sort_unstable();
        folders.dedup();
        assert_eq!(folders.len(), all.len());
    }

    #[test]
    fn library_folders_are_found_once_each() {
        let temp = Temp::new("libraries");
        for file in ["a/bin/1.dll", "a/bin/2.dll", "a/licence.txt", "b/3.dll"] {
            temp.write(file, "");
        }
        let folders = library_folders(&temp.path(""));
        assert_eq!(folders, [temp.path("a/bin"), temp.path("b")]);
    }
}
