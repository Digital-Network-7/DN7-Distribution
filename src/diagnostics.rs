//! One bounded stderr record per Rust panic, ready for offline symbolization.
use findshlibs::{Avma, IterationControl, Segment, SharedLibrary, TargetSharedLibrary};
use std::{fmt::Write as _, io::Write as _, ops::Range, panic};

const MAX_FRAMES: usize = 192;

struct Image {
    build_id: String,
    bias: usize,
    code: Vec<Range<usize>>,
}

impl Image {
    fn current() -> Option<Self> {
        let mut result = None;
        let anchor = Avma(install as *const () as usize);
        TargetSharedLibrary::each(|image| {
            if !image
                .segments()
                .any(|s| s.is_code() && s.contains_avma(image, anchor))
            {
                return IterationControl::Continue;
            }
            let code = image
                .segments()
                .filter(|s| s.is_code())
                .map(|s| {
                    let start = s.actual_virtual_memory_address(image).0;
                    start..start.saturating_add(s.len())
                })
                .collect();
            result = Some(Self {
                build_id: image
                    .id()
                    .map_or_else(|| "unknown".into(), |id| id.to_string()),
                bias: image.virtual_memory_bias().0,
                code,
            });
            IterationControl::Break
        });
        result
    }

    // An unwind IP points past the call. Move inside the call before subtracting the
    // loader's bias. This yields addresses accepted directly by addr2line, including PIE.
    fn address(&self, ip: usize) -> Option<usize> {
        let call = ip.checked_sub(1)?;
        if !self.code.iter().any(|range| range.contains(&call)) {
            return None;
        }
        call.checked_sub(self.bias)
    }
}

#[inline(never)]
pub fn install() {
    // Resolve the image before starting Tokio, outside the panic path. A panic may
    // occur while arbitrary application locks are held. Do not open files or query SQLite.
    let image = Image::current();
    panic::set_hook(Box::new(move |info| {
        let mut line = String::with_capacity(4096);
        let (build_id, mode) = image
            .as_ref()
            .map_or(("unknown", "runtime"), |i| (i.build_id.as_str(), "link"));
        let _ = write!(
            line,
            "dn7-panic version={} arch={} build_id={build_id} mode={mode}",
            env!("CARGO_PKG_VERSION"),
            std::env::consts::ARCH
        );
        if let Some(loc) = info.location() {
            let name = loc.file().rsplit(['/', '\\']).next().unwrap_or("unknown");
            let _ = write!(line, " at={name}:{}:{}", loc.line(), loc.column());
        }
        let mut pcs = [0usize; MAX_FRAMES];
        let mut count = 0;
        let mut truncated = false;
        backtrace::trace(|frame| {
            let ip = frame.ip() as usize;
            let pc = match &image {
                Some(program) => program.address(ip),
                None => ip.checked_sub(1),
            };
            if let Some(address) = pc {
                if count == pcs.len() {
                    truncated = true;
                    return false;
                }
                pcs[count] = address;
                count += 1;
            }
            true
        });
        let _ = write!(line, " truncated={truncated} pcs=");
        for (i, pc) in pcs[..count].iter().enumerate() {
            if i > 0 {
                line.push(',');
            }
            let _ = write!(line, "{pc:#x}");
        }
        line.push('\n');
        // Panic payloads may contain private inputs. Do not hand them to the default hook.
        let _ = std::io::stderr().lock().write_all(line.as_bytes());
    }));
}
