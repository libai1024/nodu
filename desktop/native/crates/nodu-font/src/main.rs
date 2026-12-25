// SPDX-License-Identifier: MIT
// `nodu-font`: standalone entry for debugging font generation and building the bundled fonts.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use nodu_font::{
    AsciiSet, FontError, FontFileFormat, FontSource, Layout, LoadedFont, bdf, collect,
    generate_project, hex, load_builtin, load_file, pack,
};

const USAGE: &str = "nodu-font — Nodu 点阵字模工具

用法：
  nodu-font generate [--project <目录>] [--fonts-dir <目录>] [--json]
      按 nodu.json 的 fonts 配置生成字模 C 文件
  nodu-font scan [--project <目录>] [--scan <glob>]... [--exclude <glob>]... [--extra <字符>] [--ascii] [--json]
      列出源码字符串与字符字面量中的非 ASCII 字符
  nodu-font render <builtin:N|字体文件> <文本> [--project <目录>] [--fonts-dir <目录>] [--layout <布局>]
      在终端预览字形
  nodu-font info <builtin:N|字体文件|文件.nfnt> [--project <目录>] [--fonts-dir <目录>]
      显示字体信息
  nodu-font convert --input <字体.bdf|.hex> --output <文件.nfnt> [--range <起-止>[,<起-止>...]]...
                    [--family <名称>] [--version <版本>] [--license <SPDX>] [--notice <文本>]... [--notice-file <文件>]...
      把 BDF / HEX 字体转换为内置字体格式（同一输入得到逐字节相同的文件）
  nodu-font unpack <文件.nfnt> --output <文件.bdf>
      把内置字体还原为 BDF 以便检查

--fonts-dir 缺省取环境变量 NODU_FONTS_DIR；--project 缺省为当前目录。
退出码：0 成功；1 操作失败；2 用法错误。";

struct Args {
    positional: Vec<String>,
    options: Vec<(String, Option<String>)>,
}

const FLAGS: &[&str] = &["--json", "--ascii"];

impl Args {
    fn parse(raw: &[String]) -> Result<Self, String> {
        let (mut positional, mut options) = (Vec::new(), Vec::new());
        let mut i = 0;
        while i < raw.len() {
            let arg = &raw[i];
            if FLAGS.contains(&arg.as_str()) {
                options.push((arg.clone(), None));
            } else if arg.starts_with("--") {
                let value = raw.get(i + 1).ok_or_else(|| format!("{arg} 需要一个值"))?;
                options.push((arg.clone(), Some(value.clone())));
                i += 1;
            } else {
                positional.push(arg.clone());
            }
            i += 1;
        }
        Ok(Self {
            positional,
            options,
        })
    }

    fn check(&self, allowed: &[&str], positional: usize) -> Result<(), String> {
        if let Some((name, _)) = self
            .options
            .iter()
            .find(|(n, _)| !allowed.contains(&n.as_str()))
        {
            return Err(format!("不认识的选项 {name}"));
        }
        if self.positional.len() != positional {
            return Err(format!(
                "需要 {positional} 个参数，实际 {} 个",
                self.positional.len()
            ));
        }
        Ok(())
    }

    fn all(&self, name: &str) -> Vec<String> {
        self.options
            .iter()
            .filter(|(n, _)| n == name)
            .filter_map(|(_, v)| v.clone())
            .collect()
    }

    fn one(&self, name: &str) -> Option<String> {
        self.all(name).pop()
    }

    fn flag(&self, name: &str) -> bool {
        self.options.iter().any(|(n, _)| n == name)
    }

    fn project(&self) -> PathBuf {
        self.one("--project")
            .map_or_else(|| PathBuf::from("."), PathBuf::from)
    }

    fn fonts_dir(&self) -> Result<PathBuf, String> {
        self.one("--fonts-dir")
            .or_else(|| std::env::var("NODU_FONTS_DIR").ok())
            .map(PathBuf::from)
            .ok_or_else(|| "需要 --fonts-dir 或环境变量 NODU_FONTS_DIR".to_owned())
    }
}

enum Failure {
    Usage(String),
    Font(FontError),
}

impl From<FontError> for Failure {
    fn from(e: FontError) -> Self {
        Self::Font(e)
    }
}

impl From<String> for Failure {
    fn from(e: String) -> Self {
        Self::Usage(e)
    }
}

impl From<&str> for Failure {
    fn from(e: &str) -> Self {
        Self::Usage(e.to_owned())
    }
}

fn io_error(context: &str, e: &std::io::Error) -> Failure {
    Failure::Font(FontError::io(context, e))
}

fn open_font(spec: &str, args: &Args) -> Result<LoadedFont, Failure> {
    if spec.starts_with("builtin:") {
        return Ok(load_builtin(&args.fonts_dir()?, spec)?);
    }
    if Path::new(spec)
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("nfnt"))
    {
        let data = std::fs::read(spec).map_err(|e| io_error(&format!("无法读取 {spec}"), &e))?;
        return Ok(LoadedFont {
            font: pack::decode(&data)?,
            label: spec.to_owned(),
            sha256: String::new(),
        });
    }
    let config = nodu_font::FontConfig {
        name: "cli".into(),
        font: spec.to_owned(),
        scan: Vec::new(),
        exclude: Vec::new(),
        extra: String::new(),
        output: "x.c".into(),
        symbol: "x".into(),
        layout: Layout::default(),
        ascii: false,
        header: false,
    };
    let format = match config.source()? {
        FontSource::Hex(_) => FontFileFormat::Hex,
        FontSource::Bdf(_) | FontSource::Builtin(_) => FontFileFormat::Bdf,
    };
    Ok(load_file(&args.project(), spec, format)?)
}

fn parse_ranges(values: &[String]) -> Result<Vec<(u32, u32)>, String> {
    let mut ranges = Vec::new();
    for item in values
        .iter()
        .flat_map(|v| v.split(','))
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let (a, b) = item.split_once('-').unwrap_or((item, item));
        let parse = |s: &str| {
            u32::from_str_radix(
                s.trim().trim_start_matches("U+").trim_start_matches("u+"),
                16,
            )
            .map_err(|_| format!("范围 {item} 无效，应为十六进制，如 4E00-9FFF"))
        };
        let (a, b) = (parse(a)?, parse(b)?);
        if a > b {
            return Err(format!("范围 {item} 的起点大于终点"));
        }
        ranges.push((a, b));
    }
    Ok(ranges)
}

fn notice_from_file(text: &str) -> String {
    let body = text
        .lines()
        .position(|l| l.starts_with("-----") || l.starts_with("SIL OPEN FONT LICENSE"))
        .unwrap_or(usize::MAX);
    let lines: Vec<&str> = text.lines().take(body).collect();
    lines.join("\n").trim().to_owned()
}

fn convert(args: &Args) -> Result<(), Failure> {
    args.check(
        &[
            "--input",
            "--output",
            "--range",
            "--family",
            "--version",
            "--license",
            "--notice",
            "--notice-file",
        ],
        0,
    )?;
    let input = args.one("--input").ok_or("需要 --input")?;
    let output = args.one("--output").ok_or("需要 --output")?;
    let data = std::fs::read(&input).map_err(|e| io_error(&format!("无法读取 {input}"), &e))?;
    let text = String::from_utf8(data)
        .map_err(|_| Failure::Font(FontError::invalid(format!("{input} 不是 UTF-8 文本。"))))?;
    let is_hex = Path::new(&input)
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("hex"));
    let mut font = if is_hex {
        hex::parse(&text)?
    } else {
        bdf::parse(&text)?
    };
    let ranges = parse_ranges(&args.all("--range"))?;
    if !ranges.is_empty() {
        font = font.subset(&ranges);
    }
    if let Some(family) = args.one("--family") {
        font.family = family;
    }
    if let Some(version) = args.one("--version") {
        font.version = version;
    }
    font.license = args.one("--license");
    let notices: Vec<&(String, Option<String>)> = args
        .options
        .iter()
        .filter(|(n, _)| n == "--notice" || n == "--notice-file")
        .collect();
    if !notices.is_empty() {
        font.notices = Vec::new();
        for (kind, value) in notices {
            let value = value.clone().unwrap_or_default();
            if kind == "--notice" {
                font.notices.push(value);
            } else {
                let text = std::fs::read_to_string(&value)
                    .map_err(|e| io_error(&format!("无法读取 {value}"), &e))?;
                font.notices.push(notice_from_file(&text));
            }
        }
    }
    let packed = pack::encode(&font);
    if pack::decode(&packed)? != font {
        return Err(FontError::new("fontCorrupt", "转换结果解码后与输入不一致。").into());
    }
    std::fs::write(&output, &packed).map_err(|e| io_error(&format!("无法写入 {output}"), &e))?;
    let raw_digest =
        sha2::Digest::finalize(<sha2::Sha256 as sha2::Digest>::new_with_prefix(&packed));
    let mut digest = String::with_capacity(raw_digest.len() * 2);
    for &b in &raw_digest {
        let _ = write!(digest, "{b:02x}");
    }
    println!(
        "{}",
        serde_json::json!({ "output": output, "glyphs": font.glyphs.len(), "bytes": packed.len(), "sha256": digest })
    );
    Ok(())
}

fn info(args: &Args) -> Result<(), Failure> {
    args.check(&["--project", "--fonts-dir"], 1)?;
    let loaded = open_font(&args.positional[0], args)?;
    let font = &loaded.font;
    let widths: std::collections::BTreeMap<u8, usize> =
        font.glyphs
            .iter()
            .fold(std::collections::BTreeMap::new(), |mut m, g| {
                *m.entry(g.advance).or_default() += 1;
                m
            });
    println!(
        "{}",
        serde_json::json!({ "label": loaded.label, "family": font.family, "version": font.version, "pixelSize": font.pixel_size, "ascent": font.ascent, "descent": font.descent,
            "glyphs": font.glyphs.len(), "advances": widths, "defaultGlyph": font.default_glyph.is_some(), "license": font.license, "notices": font.notices })
    );
    Ok(())
}

fn render(args: &Args) -> Result<(), Failure> {
    args.check(&["--project", "--fonts-dir", "--layout"], 2)?;
    let loaded = open_font(&args.positional[0], args)?;
    let font = &loaded.font;
    let layout = args
        .one("--layout")
        .map(|l| Layout::parse(&l).ok_or(format!("不认识的布局 {l}")))
        .transpose()?;
    let cells: Vec<_> = args.positional[1]
        .chars()
        .map(|c| {
            font.get(c as u32)
                .map_or_else(|| font.placeholder(c as u32), |g| font.cell(g))
        })
        .collect();
    for y in 0..usize::from(font.height()) {
        let line: String = cells
            .iter()
            .map(|cell| {
                (0..usize::from(cell.width))
                    .map(|x| if cell.pixel(x, y) { '#' } else { '.' })
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join(" ");
        println!("{line}");
    }
    for cell in &cells {
        let mut line = format!(
            "U+{:04X} 宽 {} 前进 {}{}",
            cell.code,
            cell.width,
            cell.advance,
            if cell.placeholder { " 缺字" } else { "" }
        );
        if let Some(layout) = layout {
            let _ = write!(
                line,
                " {}: {}",
                layout.name(),
                layout
                    .encode(cell)
                    .iter()
                    .map(|b| format!("{b:02X}"))
                    .collect::<Vec<_>>()
                    .join(" ")
            );
        }
        println!("{line}");
    }
    Ok(())
}

fn scan(args: &Args) -> Result<(), Failure> {
    args.check(
        &[
            "--project",
            "--scan",
            "--exclude",
            "--extra",
            "--ascii",
            "--json",
        ],
        0,
    )?;
    let root = args.project();
    let ascii = if args.flag("--ascii") {
        AsciiSet::Printable
    } else {
        AsciiSet::Exclude
    };
    let collected = collect(
        &root,
        &args.all("--scan"),
        &args.all("--exclude"),
        &args.one("--extra").unwrap_or_default(),
        ascii,
        &[],
    )?;
    if args.flag("--json") {
        let chars: Vec<_> = collected.chars.iter().map(|(c, origin)| serde_json::json!({ "char": c.to_string(), "code": format!("U+{:04X}", *c as u32), "origin": origin })).collect();
        println!(
            "{}",
            serde_json::json!({ "files": collected.files, "chars": chars, "warnings": collected.warnings })
        );
    } else {
        println!("{}", collected.chars.keys().collect::<String>());
        eprintln!(
            "{} 个字符，扫描 {} 个文件",
            collected.chars.len(),
            collected.files.len()
        );
        for warning in &collected.warnings {
            eprintln!("警告：{}", warning.message);
        }
    }
    Ok(())
}

fn generate(args: &Args) -> Result<(), Failure> {
    args.check(&["--project", "--fonts-dir", "--json"], 0)?;
    let fonts_dir = args.fonts_dir().unwrap_or_default();
    let outcomes = generate_project(&args.project(), &fonts_dir)?;
    if args.flag("--json") {
        println!("{}", serde_json::json!({ "fonts": outcomes }));
        return Ok(());
    }
    for outcome in &outcomes {
        let r = &outcome.result;
        println!(
            "{}：{} 个字形，{} 字节，{}{}",
            r.name,
            r.glyphs,
            r.bytes,
            r.output,
            if r.changed {
                "（已更新）"
            } else {
                "（无变化）"
            }
        );
        for warning in &outcome.warnings {
            eprintln!("警告：{}", warning.message);
        }
    }
    Ok(())
}

fn unpack(args: &Args) -> Result<(), Failure> {
    args.check(&["--output"], 1)?;
    let output = args.one("--output").ok_or("需要 --output")?;
    let data = std::fs::read(&args.positional[0]).map_err(|e| io_error("无法读取输入", &e))?;
    std::fs::write(&output, bdf::write(&pack::decode(&data)?))
        .map_err(|e| io_error(&format!("无法写入 {output}"), &e))?;
    Ok(())
}

fn main() -> ExitCode {
    let raw: Vec<String> = std::env::args().skip(1).collect();
    let Some(command) = raw.first() else {
        eprintln!("{USAGE}");
        return ExitCode::from(2);
    };
    let outcome = Args::parse(&raw[1..])
        .map_err(Failure::Usage)
        .and_then(|args| match command.as_str() {
            "generate" => generate(&args),
            "scan" => scan(&args),
            "render" => render(&args),
            "info" => info(&args),
            "convert" => convert(&args),
            "unpack" => unpack(&args),
            "help" | "--help" | "-h" => {
                println!("{USAGE}");
                Ok(())
            }
            other => Err(Failure::Usage(format!("不认识的命令 {other}"))),
        });
    match outcome {
        Ok(()) => ExitCode::SUCCESS,
        Err(Failure::Usage(message)) => {
            eprintln!("用法错误：{message}\n\n{USAGE}");
            ExitCode::from(2)
        }
        Err(Failure::Font(e)) => {
            if raw.iter().any(|a| a == "--json") {
                println!(
                    "{}",
                    serde_json::json!({ "error": { "code": e.code, "message": e.message } })
                );
            } else {
                eprintln!("错误（{}）：{}", e.code, e.message);
            }
            ExitCode::from(1)
        }
    }
}
