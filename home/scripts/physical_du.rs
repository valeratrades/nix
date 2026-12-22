#!/home/v/nix/home/scripts/nix-run-cached
---cargo
[package]
edition = "2024"

[dependencies]
clap = { version = "4.5.49", features = ["derive"] }
libc = "0.2"
rayon = "1"
jwalk = "0.8"
---

use clap::Parser;
use rayon::prelude::*;
use std::collections::HashSet;
use std::ffi::CString;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

/// dust-like tree of what each dir physically holds on its filesystem. Extents shared through reflinks (XFS, btrfs) are split evenly among the files sharing them, so the total is the disk's real occupancy rather than dust's sum of every copy.
#[derive(Parser)]
struct Args {
    root: PathBuf,
    /// Lines to show
    #[arg(short, default_value_t = 40)]
    n: usize,
    /// Deepest level shown
    #[arg(short, default_value_t = usize::MAX)]
    d: usize,
}

struct Node {
    parent: u32,
    depth: u32,
    name: Box<str>,
}

#[derive(Debug, Default)]
struct Mapped {
    ino: u64,
    nlink: u64,
    extents: Option<std::io::Result<(u64, Vec<(u64, u64)>)>>,
}

const FS_IOC_FIEMAP: libc::c_ulong = 0xC020_660B;
const EXTENT_LAST: u32 = 0x1;
const EXTENT_SHARED: u32 = 0x2000;
const BATCH: usize = 512;

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Extent {
    logical: u64,
    physical: u64,
    length: u64,
    reserved64: [u64; 2],
    flags: u32,
    reserved: [u32; 3],
}

#[repr(C)]
struct Fiemap {
    start: u64,
    length: u64,
    flags: u32,
    mapped: u32,
    count: u32,
    reserved: u32,
    extents: [Extent; BATCH],
}

/// (exclusive bytes, shared extents as (physical, length))
fn extents(path: &Path) -> std::io::Result<(u64, Vec<(u64, u64)>)> {
    let c = CString::new(path.as_os_str().as_bytes()).expect("paths from readdir hold no NUL");
    let fd = unsafe { libc::open(c.as_ptr(), libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NOATIME | libc::O_CLOEXEC) };
    let fd = if fd < 0 { unsafe { libc::open(c.as_ptr(), libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC) } } else { fd }; // O_NOATIME needs ownership
    if fd < 0 {
        return Err(std::io::Error::last_os_error());
    }
    let mut map = Box::new(Fiemap { start: 0, length: u64::MAX, flags: 0, mapped: 0, count: BATCH as u32, reserved: 0, extents: [Extent::default(); BATCH] });
    let (mut own, mut shared) = (0, vec![]);
    let result = loop {
        map.length = u64::MAX - map.start;
        if unsafe { libc::ioctl(fd, FS_IOC_FIEMAP, &mut *map as *mut Fiemap) } < 0 {
            break Err(std::io::Error::last_os_error());
        }
        let got = &map.extents[..map.mapped as usize];
        for e in got {
            match e.flags & EXTENT_SHARED {
                0 => own += e.length,
                _ => shared.push((e.physical, e.length)),
            }
        }
        match got.last() {
            Some(e) if e.flags & EXTENT_LAST == 0 => map.start = e.logical + e.length,
            _ => break Ok((own, shared)),
        }
    };
    unsafe { libc::close(fd) };
    result
}

fn human(b: f64) -> String {
    let (mut v, mut unit) = (b, 0);
    while v >= 1024. && unit < 4 {
        v /= 1024.;
        unit += 1;
    }
    let u = ["B", "Ki", "Mi", "Gi", "Ti"][unit];
    match v < 10. && unit > 0 {
        true => format!("{v:.1}{u}"),
        false => format!("{:.0}{u}", v),
    }
}

fn main() {
    let args = Args::parse();
    let root = args.root.canonicalize().unwrap_or_else(|e| panic!("{}: {e}", args.root.display()));

    let dev = std::fs::metadata(&root).unwrap_or_else(|e| panic!("{}: {e}", root.display())).dev();
    // the fiemap runs here, on jwalk's threads, while the walk goes on
    let walk = jwalk::WalkDirGeneric::<((), Mapped)>::new(&root).skip_hidden(false).follow_links(false).process_read_dir(move |_, dir, _, children| {
        children.retain_mut(|child| {
            let Ok(e) = child else { return true };
            let meta = match e.metadata() {
                Ok(m) => m,
                Err(err) => {
                    e.client_state.extents = Some(Err(std::io::Error::other(err)));
                    return true;
                }
            };
            if meta.dev() != dev {
                return false;
            }
            if e.file_type.is_file() {
                e.client_state = Mapped { ino: meta.ino(), nlink: meta.nlink(), extents: Some(extents(&dir.join(&e.file_name))) };
            }
            true
        });
    });

    let mut nodes: Vec<Node> = vec![];
    let mut size: Vec<f64> = vec![];
    let mut events: Vec<(u64, bool, u32)> = vec![]; // (position, is_start, node)
    let mut stack: Vec<u32> = vec![];
    let mut seen_inodes = HashSet::new();
    let mut unreadable = 0usize;
    for entry in walk {
        let Ok(entry) = entry else {
            unreadable += 1; // permission or a vanished entry; counted and reported below
            continue;
        };
        let (own, shared) = match (entry.file_type.is_dir(), entry.client_state.extents) {
            (true, _) => (0, vec![]),
            (false, None) => continue,
            (false, Some(Err(_))) => {
                unreadable += 1; // same as above
                continue;
            }
            (false, Some(Ok(_))) if entry.client_state.nlink > 1 && !seen_inodes.insert(entry.client_state.ino) => continue,
            (false, Some(Ok(x))) => x,
        };
        stack.truncate(entry.depth);
        let parent = stack.last().copied().unwrap_or(u32::MAX); // only the root has none
        let idx = nodes.len() as u32;
        nodes.push(Node {
            parent,
            depth: entry.depth as u32,
            name: match entry.depth {
                0 => root.display().to_string().into(),
                _ => entry.file_name.to_string_lossy().into(),
            },
        });
        size.push(own as f64);
        for (phys, len) in shared {
            events.push((phys, true, idx));
            events.push((phys + len, false, idx));
        }
        if entry.file_type.is_dir() {
            stack.push(idx);
        }
    }
    events.par_sort_unstable_by_key(|&(pos, start, _)| (pos, start));
    let mut active: Vec<u32> = vec![];
    let mut prev = 0;
    for (pos, start, node) in events {
        if !active.is_empty() && pos > prev {
            let part = (pos - prev) as f64 / active.len() as f64;
            for &a in &active {
                size[a as usize] += part;
            }
        }
        prev = pos;
        match start {
            true => active.push(node),
            false => {
                let at = active.iter().position(|&a| a == node).expect("every end follows its start");
                active.swap_remove(at);
            }
        }
    }
    assert!(active.is_empty());
    for i in (1..nodes.len()).rev() {
        let p = nodes[i].parent as usize;
        size[p] += size[i];
    }

    let total = size[0];
    let mut order: Vec<u32> = (0..nodes.len() as u32).filter(|&i| nodes[i as usize].depth as usize <= args.d).collect();
    order.par_sort_unstable_by(|a, b| size[*b as usize].total_cmp(&size[*a as usize]));
    let mut shown = HashSet::new();
    for &i in &order {
        if shown.len() >= args.n {
            break;
        }
        let mut cur = i;
        while cur != u32::MAX && shown.insert(cur) {
            cur = nodes[cur as usize].parent;
        }
    }
    let mut children: Vec<Vec<u32>> = vec![vec![]; nodes.len()];
    for &i in &shown {
        let p = nodes[i as usize].parent;
        if p != u32::MAX {
            children[p as usize].push(i);
        }
    }
    for c in &mut children {
        c.sort_by(|a, b| size[*a as usize].total_cmp(&size[*b as usize]));
    }

    let mut lines: Vec<(String, f64)> = vec![];
    fn draw(i: u32, prefix: &str, topmost: bool, nodes: &[Node], children: &[Vec<u32>], size: &[f64], lines: &mut Vec<(String, f64)>) {
        let kids = &children[i as usize];
        let below = format!("{prefix}{}", if topmost { "  " } else { "│ " });
        for (k, &c) in kids.iter().enumerate() {
            draw(c, &below, k == 0, nodes, children, size, lines);
        }
        let glyph = match (topmost, kids.is_empty()) {
            (true, true) => "┌──",
            (true, false) => "┌─┴",
            (false, true) => "├──",
            (false, false) => "├─┴",
        };
        lines.push((format!("{prefix}{glyph} {}", nodes[i as usize].name), size[i as usize]));
    }
    draw(0, "", true, &nodes, &children, &size, &mut lines);
    let width = lines.iter().map(|(l, _)| l.chars().count()).max().expect("the root is always drawn");
    for (l, s) in &lines {
        let filled = ((s / total) * 20.).round() as usize;
        println!("{:>5} {l:<width$} │{}{}│ {:>3.0}%", human(*s), "█".repeat(filled), " ".repeat(20 - filled), s / total * 100.);
    }

    let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
    let c = CString::new(root.as_os_str().as_bytes()).expect("canonical path holds no NUL");
    assert_eq!(unsafe { libc::statvfs(c.as_ptr(), &mut st) }, 0, "statvfs {}", root.display());
    let used = (st.f_blocks - st.f_bfree) as f64 * st.f_frsize as f64;
    let disk = st.f_blocks as f64 * st.f_frsize as f64;
    println!("filesystem: {} used of {} ({:.0}%); the rest of used is fs metadata and what lies outside {}", human(used), human(disk), used / disk * 100., root.display());
    if unreadable > 0 {
        println!("{unreadable} entries unreadable, left out");
    }
}
