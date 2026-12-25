//! Shared by the unit tests: temporary folders, stand-in tools and a small
//! made-up room.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};
use std::{env, fs, io};

use crate::files;
use crate::model::Lens;
use crate::model::tests::{LENS, write_model};
use crate::path::tests::Walk;
use crate::pipeline::Machine;
use crate::run::{Limits, Watch};
use crate::scan::tests::ply;
use crate::tools::{Pack, pinned};

/// A folder that is deleted at the end of a test. Its name has a space and
/// letters outside ASCII, because real ones do.
pub struct Temp(PathBuf);

impl Temp {
    pub fn new(name: &str) -> Temp {
        static COUNT: AtomicU32 = AtomicU32::new(0);
        let count = COUNT.fetch_add(1, Ordering::Relaxed);
        let name = format!("verimap scan ü部屋 {name} {} {count}", std::process::id());
        let folder = env::temp_dir().join(name);
        fs::create_dir_all(&folder).unwrap();
        Temp(folder)
    }

    pub fn path(&self, inside: &str) -> PathBuf {
        self.0.join(inside)
    }

    pub fn write(&self, inside: &str, content: impl AsRef<[u8]>) -> PathBuf {
        let path = self.path(inside);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, content).unwrap();
        path
    }

    /// Puts a stand-in tool with this plan into the folder (`tool.rs`).
    pub fn tool(&self, inside: &str, plan: &str) -> PathBuf {
        let path = self.path(inside).with_extension(env::consts::EXE_EXTENSION);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        // Another test may start a program at any moment. On Linux that would
        // hold a program this process is writing, and it could not be started.
        // So the stand-in copies itself.
        let copy = Command::new(stand_in())
            .arg("--copy-me-to")
            .arg(&path)
            .status();
        assert!(copy.unwrap().success());
        self.write(&format!("{inside}.plan"), plan);
        path
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Compiles `tool.rs` once, next to the test program.
fn stand_in() -> &'static Path {
    static BUILT: OnceLock<PathBuf> = OnceLock::new();
    BUILT.get_or_init(|| {
        let test = env::current_exe().unwrap();
        let exe = test.with_file_name("scan-build-stand-in");
        let exe = exe.with_extension(env::consts::EXE_EXTENSION);
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/support/tool.rs");
        let rustc = env::var_os("RUSTC").unwrap_or("rustc".into());
        let status = Command::new(rustc)
            .args(["--edition", "2024", "-o"])
            .arg(&exe)
            .arg(source)
            // Coverage flags for the tests are not for this program.
            .env_remove("RUSTFLAGS")
            .status()
            .unwrap();
        assert!(status.success());
        exe
    })
}

pub fn args(list: &[&str]) -> Vec<OsString> {
    list.iter().map(OsString::from).collect()
}

pub fn plenty(_: &Path) -> io::Result<u64> {
    Ok(1 << 40)
}

/// Limits that no test reaches by accident.
pub fn watch<'a>(folder: &'a Path, say: &'a dyn Fn(&str)) -> Watch<'a> {
    Watch {
        say,
        folder,
        limits: Limits {
            deadline: Instant::now() + Duration::from_secs(120),
            minutes: 2,
            most_bytes: 1 << 30,
            least_free: 1 << 30,
        },
        free_space: plenty,
        tick: Duration::from_millis(5),
        check: Duration::from_millis(20),
        news: Duration::from_secs(60),
    }
}

/// Pictures in the made-up room.
pub const PICTURES: usize = 24;

const COLMAP: &str = "\
on feature_extractor
copy database.db {--database_path}
on simple-path.part/sparse
copy simple {--output_path}
on learned-1-path.part/sparse
copy learned-1 {--output_path}
on learned-2-path.part/sparse
copy learned-2 {--output_path}
on learned-3-path.part/sparse
copy learned-3 {--output_path}
on strict-path.part/sparse
copy strict {--output_path}
on image_undistorter
copy flat {--output_path}
";

/// A PC without internet, where `curl` and `tar` hand out stand-ins for every
/// tool. They all follow the plans in the folder `server`, which also holds
/// what they find in the room: a camera path for each method.
pub struct Room(pub Temp);

impl Room {
    /// Every method finds the right path.
    pub fn new(name: &str) -> Room {
        let room = Room(Temp::new(name));
        let temp = &room.0;
        let server = temp.path("server");
        temp.tool("server/curl", "copy download.zip {--output}");
        temp.tool("server/tar", "copy unpacked {-C}");
        temp.write("server/download.zip", "zip");
        for tool in ["colmap", "spirula", "ffmpeg"] {
            let inside = format!("server/unpacked/bin/{tool}");
            temp.tool(&inside, &format!("at {}", server.display()));
        }
        temp.write("server/unpacked/nvidia/some.dll", "dll");
        room.plan("colmap", COLMAP);
        room.plan("spirula", "copy run.ply {--output-dir-prefix}/run/run.ply");
        temp.write("server/run.ply", ply(1500));

        let walk = Walk::new(PICTURES);
        walk.write(&server);
        for method in ["simple", "learned-1", "learned-2", "learned-3", "strict"] {
            room.finds(method, &walk);
        }
        let straight = Lens {
            bend: [0.0; 4],
            ..LENS
        };
        write_model(&temp.path("server/flat/sparse"), &walk.frames, &straight);
        temp.write("server/flat/stereo/config.txt", "");
        temp.write("server/flat/images/000001.jpg", "jpeg");
        room
    }

    /// The method finds this path from now on.
    pub fn finds(&self, method: &str, walk: &Walk) {
        let folder = self.0.path("server").join(method).join("0");
        write_model(&folder, &walk.frames, &LENS);
    }

    /// The method finds nothing from now on.
    pub fn finds_nothing(&self, method: &str) {
        fs::remove_dir_all(self.0.path("server").join(method).join("0")).unwrap();
    }

    /// Changes what a tool does.
    pub fn plan(&self, tool: &str, plan: &str) {
        self.0.write(&format!("server/{tool}.plan"), plan);
    }

    /// A folder with as many pictures as there are in the room.
    pub fn recording(&self) -> PathBuf {
        for n in 1..=PICTURES {
            let start = b"\xff\xd8\xff\xc2\0\x11\x08\x02\x80\x01\x68\x03";
            self.0.write(&format!("küche 1/bild {n}.jpg"), start);
        }
        self.0.path("küche 1")
    }

    /// Every start of a tool so far, one per line.
    pub fn calls(&self) -> String {
        fs::read_to_string(self.0.path("server/calls.txt")).unwrap_or_default()
    }

    /// The PC.
    pub fn machine(&self) -> Machine {
        let hash: &str = files::hash(&self.0.path("server/download.zip"))
            .unwrap()
            .leak();
        let program = |file: &str| {
            let path = self.0.path("server").join(file);
            path.with_extension(env::consts::EXE_EXTENSION)
        };
        let tool = |pack: &mut Pack, file: &str| {
            let path = Path::new("bin").join(file);
            let path = path.with_extension(env::consts::EXE_EXTENSION);
            pack.file = path.to_str().unwrap().to_string().leak();
        };
        let mut packs = pinned();
        tool(&mut packs.colmap, "colmap");
        tool(&mut packs.spirula, "spirula");
        tool(&mut packs.ffmpeg, "ffmpeg");
        let models = [
            &mut packs.ffmpeg,
            &mut packs.colmap,
            &mut packs.spirula,
            &mut packs.simple_places,
            &mut packs.learned_places,
            &mut packs.learned_points,
            &mut packs.learned_matcher,
        ];
        for pack in models.into_iter().chain(&mut packs.nvidia) {
            pack.sha256 = hash;
        }
        Machine {
            hold_children: || Ok(()),
            free_space: plenty,
            curl: program("curl"),
            tar: program("tar"),
            packs,
            tick: Duration::from_millis(5),
        }
    }
}
