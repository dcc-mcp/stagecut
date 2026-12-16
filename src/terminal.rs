//! Native Rust VT100 terminal renderer (asciinema v2 `.cast` + scripted CLI) and CLI PTY recorder.

use std::fs::{self, File};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use anyhow::{bail, Context, Result};
use image::{Rgba, RgbaImage};
use serde::Serialize;
use serde_json::Value;
use tempfile::NamedTempFile;
use tiny_skia::{FillRule, Paint, PathBuilder, Pixmap, Stroke, Transform};
use unicode_width::UnicodeWidthChar;

use crate::compositor::rounded_rect_path;
use crate::fonts::FontChain;
use crate::screenplay::{TerminalInput, TerminalSpec, TerminalStep, TerminalTheme};

#[cfg(test)]
mod tests;

#[derive(Clone, Debug)]
struct TimedOutput {
    at_ms: f64,
    text: String,
    typed: bool,
}

impl TimedOutput {
    fn output(at_ms: f64, text: impl Into<String>) -> Self {
        Self { at_ms, text: text.into(), typed: false }
    }
}

// Prefer a soft break at the separator before a command argument. Only the
// rendered stream changes; the typed text and event clock stay intact.
fn play_event(parser: &mut vt100::Parser, remaining: &[TimedOutput]) {
    let event = &remaining[0];
    if event.typed && event.text == " " {
        let screen = parser.screen();
        let col = usize::from(screen.cursor_position().1);
        let cols = usize::from(screen.size().1);
        let mut width = 0;
        let upcoming = remaining[1..].iter().take_while(|e| e.typed);
        for ch in upcoming.flat_map(|e| e.text.chars()) {
            if ch.is_whitespace() || ch.is_control() {
                break;
            }
            width += ch.width().unwrap_or(0);
            if width > cols {
                break;
            }
        }
        if col > 0 && width > 0 && width <= cols && col + 1 + width > cols {
            parser.process(b"\r\n");
            return;
        }
    }
    parser.process(event.text.as_bytes());
}

struct CachedParser {
    last_ms: f64,
    next_event_idx: usize,
    parser: vt100::Parser,
}

impl CachedParser {
    fn seek(&mut self, events: &[TimedOutput], time: f64, rows: u16, cols: u16) -> &vt100::Screen {
        if time + 0.001 < self.last_ms || self.parser.screen().size() != (rows, cols) {
            self.parser = vt100::Parser::new(rows, cols, 0);
            self.next_event_idx = 0;
        }
        while self.next_event_idx < events.len() && events[self.next_event_idx].at_ms <= time {
            play_event(&mut self.parser, &events[self.next_event_idx..]);
            self.next_event_idx += 1;
        }
        self.last_ms = time;
        self.parser.screen()
    }
}

#[derive(Clone)]
pub(crate) struct TerminalRenderer {
    cols: u16,
    rows: u16,
    scripted: bool,
    events: Vec<TimedOutput>,
    cache: Arc<Mutex<CachedParser>>,
    pub duration_ms: f64,
    theme: TerminalTheme,
    title: Option<String>,
    font_size: f32,
    chrome: bool,
    cursor_blink: bool,
}

impl std::fmt::Debug for TerminalRenderer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TerminalRenderer")
            .field("cols", &self.cols)
            .field("rows", &self.rows)
            .field("events", &self.events.len())
            .field("duration_ms", &self.duration_ms)
            .finish()
    }
}

// Script typing emits one event per character. Cast writers can also split a
// literal anywhere. Match before playback so even the first frame is safe.
fn redact_events(events: &mut [TimedOutput], patterns: &[String], automatic: bool) {
    if !automatic && patterns.iter().all(String::is_empty) {
        return;
    }
    let text: String = events.iter().map(|e| e.text.as_str()).collect();
    let masked = crate::privacy_text::mask(&text, patterns, automatic);
    let mut offset = 0;
    for event in events {
        let end = offset + event.text.len();
        if masked[offset..end].contains(&true) {
            event.text = text[offset..end]
                .char_indices()
                .map(|(i, ch)| if masked[offset + i] && !ch.is_control() { '•' } else { ch })
                .collect();
        }
        offset = end;
    }
}

impl TerminalRenderer {
    pub(crate) fn review_text(&self) -> String {
        let mut text = self.title.clone().unwrap_or_default();
        text.push('\n');
        for event in &self.events {
            text.push_str(&event.text);
        }
        text
    }

    pub fn compile(spec: &TerminalSpec, root: &Path) -> Result<Self> {
        let (cols, rows, mut events, natural_dur) = match &spec.input {
            TerminalInput::Cast { path } => load_asciinema_v2(&root.join(path))?,
            TerminalInput::Script { cols, rows, steps } => compile_script(*cols, *rows, steps)?,
        };

        redact_events(&mut events, &spec.redact_patterns, spec.auto_redact);
        let title = spec.title.as_ref().map(|title| {
            let mut event = TimedOutput::output(0., title);
            redact_events(std::slice::from_mut(&mut event), &spec.redact_patterns, spec.auto_redact);
            event.text
        });

        let cache = Arc::new(Mutex::new(CachedParser {
            last_ms: -1.0,
            next_event_idx: 0,
            parser: vt100::Parser::new(rows, cols, 0),
        }));

        Ok(Self {
            cols,
            rows,
            scripted: matches!(spec.input, TerminalInput::Script { .. }),
            events,
            cache,
            duration_ms: natural_dur.max(500.0),
            theme: spec.theme,
            title,
            font_size: spec.font_size.clamp(10.0, 40.0),
            chrome: spec.chrome,
            cursor_blink: spec.cursor_blink,
        })
    }

    pub fn render_at(&self, local_ms: f64, width: u32, height: u32) -> RgbaImage {
        let t = local_ms.max(0.0);
        let pal = theme_palette(self.theme);
        let mut img = crate::backdrop::desktop_backdrop(
            crate::screenplay::DesktopPreset::Dusk,
            width.max(1),
            height.max(1),
        );

        let scale = (width.min(height) as f32 / 720.0).clamp(0.5, 2.2);
        let mono = FontChain::default_mono();
        let ui = FontChain::default_ui();

        let margin = (38.0 * scale).round();
        let win_x = margin;
        let win_y = margin;
        let win_w = (width as f32 - margin * 2.0).max(160.0);
        let win_h = (height as f32 - margin * 2.0).max(120.0);
        let radius = 14.0 * scale;
        let header_h = if self.chrome { 38.0 * scale } else { 0.0 };

        if let Some(mut pm) = Pixmap::new(width, height) {
            if let Some(shadow) = rounded_rect_path(win_x + 3.0, win_y + 10.0, win_w, win_h, radius + 2.0) {
                let mut sp = Paint::default();
                sp.anti_alias = true;
                sp.set_color_rgba8(0, 0, 0, 125);
                pm.fill_path(&shadow, &sp, FillRule::Winding, Transform::identity(), None);
            }
            if let Some(win) = rounded_rect_path(win_x, win_y, win_w, win_h, radius) {
                let mut fp = Paint::default();
                fp.anti_alias = true;
                fp.set_color_rgba8(pal.bg[0], pal.bg[1], pal.bg[2], 255);
                let mut bp = Paint::default();
                bp.anti_alias = true;
                bp.set_color_rgba8(pal.border[0], pal.border[1], pal.border[2], 200);
                let mut st = Stroke::default();
                st.width = 1.2;
                pm.fill_path(&win, &fp, FillRule::Winding, Transform::identity(), None);
                pm.stroke_path(&win, &bp, &st, Transform::identity(), None);
            }
            if self.chrome {
                let ty = win_y + header_h * 0.5;
                let r = (5.2 * scale).clamp(3.0, 8.0);
                for (i, [cr, cg, cb]) in [[255, 95, 87], [254, 188, 46], [40, 200, 64]].iter().enumerate() {
                    if let Some(c) = PathBuilder::from_circle(win_x + 20.0 * scale + i as f32 * 17.0 * scale, ty, r) {
                        let mut cp_paint = Paint::default();
                        cp_paint.anti_alias = true;
                        cp_paint.set_color_rgba8(*cr, *cg, *cb, 255);
                        pm.fill_path(&c, &cp_paint, FillRule::Winding, Transform::identity(), None);
                    }
                }
            }
            composite_pixmap(&mut img, &pm);
        }

        if self.chrome {
            if let Some(title) = self.title.as_deref().filter(|s| !s.trim().is_empty()) {
                let t_fs = (13.0 * scale).clamp(10.0, 20.0);
                let fitted = ui.fit_text_width(title, t_fs, (win_w * 0.6).max(40.0));
                let tw = ui.measure_text_width(&fitted, t_fs);
                ui.draw_text_centered_y(
                    &mut img,
                    &fitted,
                    win_x + (win_w - tw) * 0.5,
                    win_y + header_h * 0.5,
                    t_fs,
                    pal.muted,
                    0.95,
                );
            }
        }

        let pad_x = 24.0 * scale;
        let pad_y = 18.0 * scale;
        let inner_w = (win_w - pad_x * 2.0).max(40.0);
        let inner_h = (win_h - header_h - pad_y * 2.0).max(30.0);

        // Reflow scripts at the readable minimum instead of clipping columns
        // after VT100 has wrapped. Casts keep their recorded cursor coordinates.
        const MIN_FONT: f32 = 9.0;
        const LINE_HEIGHT: f32 = 1.34;
        let advance = (mono.measure_text_width("M", 16.) / 16.).max(0.56);
        let (cols, rows) = if self.scripted {
            let fit_cols = (inner_w / (MIN_FONT * advance)).floor() as u16;
            let fit_rows = (inner_h / (MIN_FONT * LINE_HEIGHT)).floor() as u16;
            (self.cols.min(fit_cols.max(1)), self.rows.min(fit_rows.max(1)))
        } else {
            (self.cols, self.rows)
        };
        let fs = (self.font_size * scale).clamp(MIN_FONT, 36.0)
            .min(inner_w / (cols as f32 * advance))
            .min(inner_h / (rows as f32 * LINE_HEIGHT));
        let cell_w = fs * advance;
        let cell_h = (fs * LINE_HEIGHT).ceil().min(inner_h / rows as f32);
        let origin_x = win_x + pad_x;
        let origin_y = win_y + header_h + pad_y;

        let mut guard = self.cache.lock().unwrap();
        let screen = guard.seek(&self.events, t, rows, cols);
        let cursor_pos = screen.cursor_position();
        let show_cursor = !screen.hide_cursor()
            && (!self.cursor_blink || ((local_ms / 520.0).floor() as i64 % 2 == 0));

        for r in 0..rows {
            let cy = origin_y + r as f32 * cell_h;
            if cy + cell_h > win_y + win_h - 4.0 {
                break;
            }
            let mut col = 0_u16;
            while col < cols {
                let Some(cell) = screen.cell(r, col) else {
                    col += 1;
                    continue;
                };
                if cell.is_wide_continuation() {
                    col += 1;
                    continue;
                }
                let cx = origin_x + col as f32 * cell_w;
                if cx + cell_w > win_x + win_w - 6.0 {
                    break;
                }

                let cell_bg = resolve_color(cell.bgcolor(), pal.bg, &pal);
                let mut cell_fg = resolve_color(cell.fgcolor(), pal.fg, &pal);
                let mut bg_rgb = cell_bg;
                if cell.inverse() {
                    std::mem::swap(&mut bg_rgb, &mut cell_fg);
                }
                if bg_rgb != pal.bg {
                    fill_rect_fast(&mut img, cx, cy, cell_w * if cell.is_wide() { 2.0 } else { 1.0 }, cell_h, bg_rgb);
                }

                let is_cursor = show_cursor && cursor_pos == (r, col);
                if is_cursor {
                    fill_rect_fast(&mut img, cx, cy + 1.0, cell_w.max(2.0), cell_h - 2.0, pal.cursor);
                    cell_fg = pal.bg;
                }

                let contents = cell.contents();
                if !contents.is_empty() && contents != " " {
                    mono.draw_text_centered_y(
                        &mut img,
                        &contents,
                        cx,
                        cy + cell_h * 0.5,
                        fs,
                        cell_fg,
                        1.0,
                    );
                }

                col += if cell.is_wide() { 2 } else { 1 };
            }
        }

        img
    }
}

fn fill_rect_fast(img: &mut RgbaImage, x: f32, y: f32, w: f32, h: f32, rgb: [u8; 3]) {
    let x0 = (x.floor() as i32).clamp(0, img.width() as i32) as u32;
    let y0 = (y.floor() as i32).clamp(0, img.height() as i32) as u32;
    let x1 = ((x + w).ceil() as i32).clamp(0, img.width() as i32) as u32;
    let y1 = ((y + h).ceil() as i32).clamp(0, img.height() as i32) as u32;
    let px = Rgba([rgb[0], rgb[1], rgb[2], 255]);
    for py in y0..y1 {
        for pxx in x0..x1 {
            img[(pxx, py)] = px;
        }
    }
}

struct Palette {
    bg: [u8; 3],
    fg: [u8; 3],
    muted: [u8; 3],
    border: [u8; 3],
    cursor: [u8; 3],
    ansi: [[u8; 3]; 16],
}

fn theme_palette(theme: TerminalTheme) -> Palette {
    match theme {
        TerminalTheme::CatppuccinMocha => Palette {
            bg: [30, 30, 46],
            fg: [205, 214, 244],
            muted: [166, 173, 200],
            border: [69, 71, 90],
            cursor: [245, 224, 220],
            ansi: [
                [69, 71, 90], [243, 139, 168], [166, 227, 161], [249, 226, 175],
                [137, 180, 250], [245, 194, 231], [148, 226, 213], [186, 194, 222],
                [88, 91, 112], [243, 139, 168], [166, 227, 161], [249, 226, 175],
                [137, 180, 250], [245, 194, 231], [148, 226, 213], [205, 214, 244],
            ],
        },
        TerminalTheme::Dracula => Palette {
            bg: [40, 42, 54],
            fg: [248, 248, 242],
            muted: [158, 168, 204],
            border: [68, 71, 90],
            cursor: [248, 248, 242],
            ansi: [
                [33, 34, 44], [255, 85, 85], [80, 250, 123], [241, 250, 140],
                [189, 147, 249], [255, 121, 198], [139, 233, 253], [248, 248, 242],
                [98, 114, 164], [255, 110, 110], [105, 255, 148], [255, 255, 165],
                [214, 172, 255], [255, 146, 223], [164, 255, 255], [255, 255, 255],
            ],
        },
        TerminalTheme::OneDark => Palette {
            bg: [40, 44, 52],
            fg: [171, 178, 191],
            muted: [127, 132, 142],
            border: [62, 68, 81],
            cursor: [82, 139, 255],
            ansi: [
                [40, 44, 52], [224, 108, 117], [152, 195, 121], [229, 192, 123],
                [97, 175, 239], [198, 120, 221], [86, 182, 194], [171, 178, 191],
                [92, 99, 112], [224, 108, 117], [152, 195, 121], [229, 192, 123],
                [97, 175, 239], [198, 120, 221], [86, 182, 194], [255, 255, 255],
            ],
        },
        TerminalTheme::GithubDark => Palette {
            bg: [22, 27, 34],
            fg: [230, 237, 243],
            muted: [139, 148, 158],
            border: [48, 54, 61],
            cursor: [88, 166, 255],
            ansi: [
                [72, 79, 88], [255, 123, 114], [63, 185, 80], [210, 153, 34],
                [88, 166, 255], [188, 140, 255], [57, 197, 207], [177, 186, 196],
                [110, 118, 129], [255, 161, 152], [86, 211, 100], [227, 179, 65],
                [121, 192, 255], [210, 168, 255], [86, 212, 221], [240, 246, 252],
            ],
        },
        TerminalTheme::GithubLight => Palette {
            bg: [255, 255, 255],
            fg: [31, 35, 40],
            muted: [101, 109, 118],
            border: [208, 215, 222],
            cursor: [9, 105, 218],
            ansi: [
                [36, 41, 47], [207, 34, 46], [17, 99, 41], [154, 103, 0],
                [9, 105, 218], [130, 80, 223], [27, 124, 131], [110, 119, 129],
                [87, 96, 106], [164, 14, 38], [26, 127, 55], [191, 135, 0],
                [33, 139, 255], [164, 117, 249], [49, 146, 170], [140, 149, 159],
            ],
        },
    }
}

fn resolve_color(color: vt100::Color, default: [u8; 3], pal: &Palette) -> [u8; 3] {
    match color {
        vt100::Color::Default => default,
        vt100::Color::Idx(idx) => {
            if (idx as usize) < 16 {
                pal.ansi[idx as usize]
            } else if idx < 232 {
                let c = idx - 16;
                let r = c / 36;
                let g = (c % 36) / 6;
                let b = c % 6;
                let map = |v: u8| if v == 0 { 0 } else { 55 + v * 40 };
                [map(r), map(g), map(b)]
            } else {
                let g = 8 + (idx - 232) * 10;
                [g, g, g]
            }
        }
        vt100::Color::Rgb(r, g, b) => [r, g, b],
    }
}

fn load_asciinema_v2(path: &Path) -> Result<(u16, u16, Vec<TimedOutput>, f64)> {
    let file = File::open(path).with_context(|| format!("Open cast file {}", path.display()))?;
    let mut reader = BufReader::new(file);
    let mut header_line = String::new();
    reader.read_line(&mut header_line)?;
    let header: Value =
        serde_json::from_str(header_line.trim()).context("Parse asciinema v2 header")?;
    let cols = header
        .get("width")
        .and_then(|v| v.as_u64())
        .unwrap_or(96)
        .clamp(20, 300) as u16;
    let rows = header
        .get("height")
        .and_then(|v| v.as_u64())
        .unwrap_or(26)
        .clamp(6, 120) as u16;

    let mut events = Vec::new();
    let mut max_ms = 0.0_f64;
    for line in reader.lines() {
        let line = line?;
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let arr: Vec<Value> = match serde_json::from_str(trimmed) {
            Ok(v) => v,
            Err(_) => continue,
        };
        if arr.len() >= 3 && arr[1].as_str() == Some("o") {
            let at_ms = arr[0].as_f64().unwrap_or(0.0).max(0.0) * 1000.0;
            if let Some(data) = arr[2].as_str() {
                max_ms = max_ms.max(at_ms);
                events.push(TimedOutput::output(at_ms, data));
            }
        }
    }
    Ok((cols, rows, events, max_ms + 800.0))
}

fn compile_script(
    cols: u16,
    rows: u16,
    steps: &[TerminalStep],
) -> Result<(u16, u16, Vec<TimedOutput>, f64)> {
    let mut events = Vec::new();
    let mut cursor_ms = 0.0_f64;
    for step in steps {
        match step {
            TerminalStep::Type { text, cps } => {
                let char_ms = 1000.0 / cps.unwrap_or(22).clamp(2, 120) as f64;
                // VT100 LF alone retains the cursor column. An Enter is one
                // timed event, even when the script uses Windows line endings.
                for ch in text.replace("\r\n", "\n").chars() {
                    events.push(TimedOutput {
                        at_ms: cursor_ms,
                        text: if ch == '\n' { "\r\n".into() } else { ch.to_string() },
                        typed: true,
                    });
                    cursor_ms += char_ms;
                }
            }
            TerminalStep::Output { text, delay_ms } => {
                cursor_ms += *delay_ms as f64;
                let normalized = text.replace("\r\n", "\n").replace('\n', "\r\n");
                events.push(TimedOutput::output(cursor_ms, normalized));
            }
            TerminalStep::Wait { ms } => {
                cursor_ms += *ms as f64;
            }
            TerminalStep::Clear => {
                events.push(TimedOutput::output(cursor_ms, "\x1b[2J\x1b[H"));
            }
        }
    }
    Ok((cols.clamp(20, 300), rows.clamp(6, 120), events, cursor_ms + 700.0))
}

fn composite_pixmap(img: &mut RgbaImage, pm: &Pixmap) {
    let row_bytes = img.width() as usize * 4;
    for (y, src) in pm.data().chunks_exact(row_bytes).enumerate() {
        let dst = &mut img.as_mut()[y * row_bytes..(y + 1) * row_bytes];
        for (d, s) in dst.chunks_exact_mut(4).zip(src.chunks_exact(4)) {
            let sa = s[3] as u32;
            if sa == 0 {
                continue;
            }
            if sa == 255 {
                d[0] = s[0];
                d[1] = s[1];
                d[2] = s[2];
                d[3] = 255;
            } else {
                let inv = 255 - sa;
                d[0] = (s[0] as u32 + (d[0] as u32 * inv + 127) / 255).min(255) as u8;
                d[1] = (s[1] as u32 + (d[1] as u32 * inv + 127) / 255).min(255) as u8;
                d[2] = (s[2] as u32 + (d[2] as u32 * inv + 127) / 255).min(255) as u8;
                d[3] = 255;
            }
        }
    }
}

#[derive(Debug, Serialize)]
pub struct RecordCliReport {
    pub output: String,
    pub exit_code: i32,
    pub duration_ms: u64,
    pub events: usize,
    pub cols: u16,
    pub rows: u16,
}

// Pipes have arbitrary read boundaries. Decode each stream independently so
// a split CRLF or multi-byte character is identical to a single read.
fn read_pipe(mut stream: impl Read, mut emit: impl FnMut(String)) -> std::io::Result<()> {
    let mut buf = [0u8; 4096];
    let mut pending = 0;
    let mut after_cr = false;
    loop {
        let n = match stream.read(&mut buf[pending..]) {
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            result => result?,
        };
        let len = pending + n;
        if len == 0 {
            break;
        }
        let mut end = len;
        if n > 0 {
            // A valid UTF-8 scalar spans at most four bytes. Keep only a
            // trailing incomplete scalar, replacing invalid bytes normally.
            let start = buf[..len].iter().rposition(|b| b & 0xc0 != 0x80);
            if let Some(i) = start {
                if std::str::from_utf8(&buf[i..len]).is_err_and(|e| e.error_len().is_none()) {
                    end = i;
                }
            }
        }
        if end > 0 {
            let mut text = String::with_capacity(end);
            for ch in String::from_utf8_lossy(&buf[..end]).chars() {
                if ch == '\n' && !after_cr {
                    text.push('\r');
                }
                text.push(ch);
                after_cr = ch == '\r';
            }
            emit(text);
        }
        buf.copy_within(end..len, 0);
        pending = len - end;
        if n == 0 {
            break;
        }
    }
    Ok(())
}

/// Execute a real CLI command, capture stdout+stderr with exact elapsed timestamps,
/// and atomically write an asciinema v2 `.cast` file (never overwriting existing files).
pub fn record_cli_to_cast(
    output_path: &Path,
    cols: u16,
    rows: u16,
    title: Option<&str>,
    program: &str,
    args: &[String],
) -> Result<RecordCliReport> {
    if output_path.exists() {
        bail!("Refusing to overwrite existing output {}", output_path.display());
    }
    let parent = output_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    if !parent.exists() {
        fs::create_dir_all(parent)?;
    }

    let start = Instant::now();
    let mut cmd = Command::new(program);
    cmd.args(args)
        .env("CLICOLOR_FORCE", "1")
        .env("FORCE_COLOR", "1")
        .env("COLUMNS", cols.to_string())
        .env("LINES", rows.to_string())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let mut child = cmd
        .spawn()
        .with_context(|| format!("Failed to spawn command `{program}`"))?;

    let captured: Arc<Mutex<Vec<(f64, String)>>> = Arc::new(Mutex::new(Vec::new()));
    let cmd_line = if args.is_empty() {
        program.to_string()
    } else {
        format!("{program} {}", args.join(" "))
    };
    {
        let mut guard = captured.lock().unwrap();
        // Type prompt banner nicely at t=0..0.35s so viewer sees the command being invoked
        let display = cmd_line.replace("\r\n", "\n").replace('\n', "\r\n");
        guard.push((0.02, format!("\x1b[1;36m$\x1b[0m {display}\r\n")));
    }

    let capture = |pipe: Box<dyn Read + Send>| {
        let sink = Arc::clone(&captured);
        std::thread::spawn(move || {
            read_pipe(pipe, |text| {
                let t = start.elapsed().as_secs_f64() + 0.18;
                sink.lock().unwrap().push((t, text));
            })
        })
    };
    let h_out = capture(Box::new(child.stdout.take().context("Missing piped stdout")?));
    let h_err = capture(Box::new(child.stderr.take().context("Missing piped stderr")?));
    let status = child.wait()?;
    for worker in [h_out, h_err] {
        worker.join().map_err(|_| anyhow::anyhow!("CLI output reader stopped unexpectedly"))??;
    }

    let exit_code = status.code().unwrap_or(1);
    let mut rows_out = captured.lock().unwrap().clone();
    rows_out.sort_by(|a, b| a.0.total_cmp(&b.0));

    let total_dur_s = rows_out
        .last()
        .map(|(t, _)| *t + 0.6)
        .unwrap_or(1.0);

    let mut tmp = NamedTempFile::new_in(parent)?;
    let header = serde_json::json!({
        "version": 2,
        "width": cols,
        "height": rows,
        "title": title.unwrap_or(&cmd_line),
        "env": { "TERM": "xterm-256color" }
    });
    writeln!(tmp, "{header}")?;
    for (t, txt) in &rows_out {
        let ev = serde_json::json!([(*t * 1000.0).round() / 1000.0, "o", txt]);
        writeln!(tmp, "{ev}")?;
    }
    tmp.persist_noclobber(output_path)
        .map_err(|e| anyhow::anyhow!("Persist cast {}: {}", output_path.display(), e.error))?;

    Ok(RecordCliReport {
        output: output_path.to_string_lossy().into_owned(),
        exit_code,
        duration_ms: (total_dur_s * 1000.0).round() as u64,
        events: rows_out.len(),
        cols,
        rows,
    })
}
