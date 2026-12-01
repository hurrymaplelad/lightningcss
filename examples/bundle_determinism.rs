//! Repro: lightningcss `Bundler` output depends on which parallel @import load wins a race.
//!
//! root.css imports z.css and w.css; each of them imports p.css under `print`.
//! Bundling the same in-memory inputs many times on a multi-threaded rayon pool
//! should always produce the same CSS and source map.
//!
//! Usage: cargo run --release --example bundle_determinism -- [N=2000] [THREADS=8] [--minify]

use lightningcss::bundler::{Bundler, ResolveResult, SourceProvider};
use lightningcss::stylesheet::{MinifyOptions, ParserOptions, PrinterOptions};
use parcel_sourcemap::SourceMap;
use rayon::prelude::*;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

struct MemoryProvider(HashMap<PathBuf, String>);

impl SourceProvider for MemoryProvider {
  type Error = std::io::Error;

  fn read<'a>(&'a self, file: &Path) -> Result<&'a str, Self::Error> {
    self
      .0
      .get(file)
      .map(|s| s.as_str())
      .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, file.display().to_string()))
  }

  fn resolve(&self, specifier: &str, originating_file: &Path) -> Result<ResolveResult, Self::Error> {
    Ok(originating_file.with_file_name(specifier).into())
  }
}

fn provider() -> MemoryProvider {
  let mut map = HashMap::new();
  map.insert(
    "/root.css".into(),
    "@import \"z.css\";\n@import \"w.css\";\n.root { color: black }\n".into(),
  );
  map.insert(
    "/z.css".into(),
    "/*! z license */\n@import \"p.css\" print;\n.z { color: red }\n".into(),
  );
  map.insert(
    "/w.css".into(),
    "/*! w license */\n@import \"p.css\" print;\n.w { color: blue }\n".into(),
  );
  map.insert("/p.css".into(), "/*! p license */\n.p { color: green }\n".into());
  MemoryProvider(map)
}

fn bundle_once(fs: &MemoryProvider, minify: bool) -> (String, String) {
  let mut sm = SourceMap::new("/");
  let mut stylesheet = {
    let mut bundler = Bundler::new(fs, Some(&mut sm), ParserOptions::default());
    bundler.bundle(Path::new("/root.css")).unwrap()
  };
  if minify {
    stylesheet.minify(MinifyOptions::default()).unwrap();
  }
  // The bundler registers each loaded file as a source in `sm`; the printer then
  // writes mappings into the same map (as the lightningcss CLI does).
  let css = stylesheet
    .to_css(PrinterOptions {
      minify,
      source_map: Some(&mut sm),
      ..PrinterOptions::default()
    })
    .unwrap()
    .code;
  let map = sm.to_json(None).unwrap();
  (css, map)
}

fn modal_misses(results: &[String]) -> (usize, usize, String) {
  let mut counts: HashMap<&String, usize> = HashMap::new();
  for r in results {
    *counts.entry(r).or_default() += 1;
  }
  let (modal, n) = counts.iter().max_by_key(|(_, n)| **n).unwrap();
  (results.len() - n, counts.len(), (*modal).clone())
}

fn main() {
  let args: Vec<String> = std::env::args().skip(1).collect();
  let minify = args.iter().any(|a| a == "--minify");
  let nums: Vec<usize> = args.iter().filter_map(|a| a.parse().ok()).collect();
  let n = *nums.first().unwrap_or(&2000);
  let threads = *nums.get(1).unwrap_or(&8);

  let fs = provider();
  let pool = rayon::ThreadPoolBuilder::new().num_threads(threads).build().unwrap();
  let results: Vec<(String, String)> =
    pool.install(|| (0..n).into_par_iter().map(|_| bundle_once(&fs, minify)).collect());

  let css: Vec<String> = results.iter().map(|r| r.0.clone()).collect();
  let maps: Vec<String> = results.iter().map(|r| r.1.clone()).collect();
  let both: Vec<String> = results.iter().map(|r| format!("{}\n{}", r.0, r.1)).collect();
  let (css_miss, css_variants, modal_css) = modal_misses(&css);
  let (map_miss, map_variants, _) = modal_misses(&maps);
  let (any_miss, _, _) = modal_misses(&both);

  println!("threads={threads} minify={minify} N={n}");
  println!("css differs from modal: {css_miss}/{n} ({css_variants} variants)");
  println!("map differs from modal: {map_miss}/{n} ({map_variants} variants)");
  println!("css or map differs:     {any_miss}/{n}");
  if std::env::var_os("SHOW_VARIANTS").is_some() {
    let mut seen = Vec::new();
    for (c, m) in &results {
      if !seen.contains(&(c, m)) {
        seen.push((c, m));
      }
    }
    for (i, (c, m)) in seen.iter().enumerate() {
      println!("--- variant {i} ---\n{c}\n{m}");
    }
  } else {
    println!("--- modal css ---\n{modal_css}");
  }
  if any_miss > 0 {
    std::process::exit(1);
  }
}
