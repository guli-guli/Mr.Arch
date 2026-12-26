use super::*;
use std::{
    fmt::Write,
    fs,
    io::{self, Read},
    path::Path,
    process::{Command, Stdio},
    time::{Duration, Instant},
};
fn safe(name: &str) -> String {
    name.replace(['\n', '\r'], " ")
}
pub fn export_obj(bodies: &[BodyMesh]) -> String {
    let mut s = String::from("# Mr.Arch - millimeters\n");
    let mut base = 1;
    for m in bodies {
        writeln!(s, "o {}_{}", m.element_id, safe(&m.name)).unwrap();
        for p in &m.vertices {
            writeln!(s, "v {} {} {}", p.x, p.y, p.z).unwrap()
        }
        for (i, _) in m.vertices.iter().enumerate() {
            let n = m.normals.get(i).copied().unwrap_or(Vec3d::Z);
            writeln!(s, "vn {} {} {}", n.x, n.y, n.z).unwrap()
        }
        for tri in &m.triangles {
            let [a, b, c] = tri.map(|i| i as usize + base);
            writeln!(s, "f {a}//{a} {b}//{b} {c}//{c}").unwrap()
        }
        base += m.vertices.len();
    }
    s
}
pub fn export_stl_ascii(bodies: &[BodyMesh]) -> String {
    let mut s = String::from("solid MrArch\n");
    for m in bodies {
        for t in &m.triangles {
            let [Some(&a), Some(&b), Some(&c)] = t.map(|i| m.vertices.get(i as usize)) else {
                continue;
            };
            let Some(n) = (b - a).cross(c - a).try_normalize() else {
                continue;
            };
            writeln!(s, "  facet normal {} {} {}\n    outer loop", n.x, n.y, n.z).unwrap();
            for p in [a, b, c] {
                writeln!(s, "      vertex {} {} {}", p.x, p.y, p.z).unwrap()
            }
            s.push_str("    endloop\n  endfacet\n");
        }
    }
    s.push_str("endsolid MrArch\n");
    s
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum DwgConversionResult {
    Converted { converter: String },
    Unavailable,
    Failed { message: String },
}
fn run(cmd: &mut Command) -> io::Result<()> {
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    let start = Instant::now();
    loop {
        if let Some(status) = child.try_wait()? {
            return if status.success() {
                Ok(())
            } else {
                Err(io::Error::other(status.to_string()))
            };
        }
        if start.elapsed() > Duration::from_secs(60) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "DWG conversion timed out",
            ));
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}
/// Use isolated folders (ODA converts entire directories), verify the binary
/// signature, then atomically replace the destination on its own filesystem.
pub fn try_convert_dxf_to_dwg(dxf_path: &Path, dwg_path: &Path) -> DwgConversionResult {
    if dxf_path == dwg_path
        || (dxf_path.exists()
            && dwg_path.exists()
            && fs::canonicalize(dxf_path).ok() == fs::canonicalize(dwg_path).ok())
    {
        return DwgConversionResult::Failed {
            message: "source and destination must differ".into(),
        };
    }
    static SERIAL: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let suffix = SERIAL.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = dwg_path
        .parent()
        .unwrap_or(Path::new("."))
        .join(format!(".mrarch-dwg-{}-{suffix}", std::process::id()));
    if let Err(e) = fs::create_dir(&dir) {
        return DwgConversionResult::Failed {
            message: e.to_string(),
        };
    }
    let convert = || -> io::Result<DwgConversionResult> {
        let input = dir.join("in");
        let output = dir.join("out");
        fs::create_dir(&input)?;
        fs::create_dir(&output)?;
        let source = input.join("model.dxf");
        fs::copy(dxf_path, &source)?;
        let mut errors = vec![];
        for tool in ["dxf2dwg", "ODAFileConverter"] {
            let mut cmd = Command::new(tool);
            if tool == "dxf2dwg" {
                cmd.args(["--as", "r2000", "-o"])
                    .arg(output.join("output.dwg"))
                    .arg(&source);
            } else {
                cmd.arg(&input)
                    .arg(&output)
                    .args(["ACAD2000", "DWG", "0", "1", "*.dxf"]);
            }
            match run(&mut cmd) {
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                Err(e) => {
                    errors.push(format!("{tool}: {e}"));
                    continue;
                }
                Ok(()) => {}
            }
            for entry in fs::read_dir(&output)? {
                let file = entry?;
                if !file.file_type()?.is_file() || file.metadata()?.len() < 128 {
                    continue;
                }
                let path = file.path();
                if !path
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("dwg"))
                {
                    continue;
                }
                if (tool == "dxf2dwg") != (path.file_stem() == Some("output".as_ref())) {
                    continue;
                }
                let mut signature = [0; 6];
                fs::File::open(&path)?.read_exact(&mut signature)?;
                if &signature == b"AC1015" {
                    fs::rename(path, dwg_path)?;
                    return Ok(DwgConversionResult::Converted {
                        converter: tool.into(),
                    });
                }
            }
            errors.push(format!("{tool}: no valid R2000 DWG produced"));
        }
        Ok(if errors.is_empty() {
            DwgConversionResult::Unavailable
        } else {
            DwgConversionResult::Failed {
                message: errors.join(", "),
            }
        })
    };
    let result = convert().unwrap_or_else(|e| DwgConversionResult::Failed {
        message: e.to_string(),
    });
    let _ = fs::remove_dir_all(dir);
    result
}
