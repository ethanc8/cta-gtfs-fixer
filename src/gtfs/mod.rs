//! Minimal untyped GTFS I/O. Unknown columns and files round-trip untouched.
//! `stop_times.txt` is large and is never fully loaded: it is streamed through,
//! and fixes may load the rows of selected trips and append new rows.

pub mod calendar;
pub mod time;

use crate::error::{FixError, Result};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::File;
use std::io::{BufWriter, Cursor, Read, Write};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Default)]
pub struct Table {
    pub headers: Vec<String>,
    pub rows: Vec<Vec<String>>,
}

impl Table {
    pub fn from_reader<R: Read>(r: R) -> Result<Table> {
        let mut rdr = csv::ReaderBuilder::new().flexible(true).from_reader(r);
        let headers: Vec<String> = rdr
            .headers()?
            .iter()
            .map(|h| h.trim_start_matches('\u{feff}').to_string())
            .collect();
        let mut rows = vec![];
        for rec in rdr.records() {
            let rec = rec?;
            let mut row: Vec<String> = rec.iter().map(str::to_string).collect();
            row.resize(headers.len(), String::new());
            rows.push(row);
        }
        Ok(Table { headers, rows })
    }
    pub fn col(&self, name: &str) -> Option<usize> {
        self.headers.iter().position(|h| h == name)
    }
    pub fn must_col(&self, name: &str) -> Result<usize> {
        self.col(name)
            .ok_or_else(|| FixError::Other(format!("missing column {name}")))
    }
    /// Append a row built from (column, value) pairs; absent columns are blank.
    pub fn push(&mut self, fields: &[(&str, String)]) {
        let mut row = vec![String::new(); self.headers.len()];
        for (k, v) in fields {
            if let Some(i) = self.col(k) {
                row[i] = v.clone();
            }
        }
        self.rows.push(row);
    }
    pub fn write<W: Write>(&self, w: W) -> Result<()> {
        let mut wr = csv::Writer::from_writer(w);
        wr.write_record(&self.headers)?;
        for r in &self.rows {
            wr.write_record(r)?;
        }
        wr.flush()?;
        Ok(())
    }
}

enum Source {
    None,
    Zip(PathBuf),
    Dir(PathBuf),
}

pub struct Feed {
    /// All `.txt` tables except stop_times.txt, keyed by file name.
    pub tables: BTreeMap<String, Table>,
    /// Non-table files (license html, ...).
    pub other_files: BTreeMap<String, Vec<u8>>,
    pub stop_times_headers: Vec<String>,
    /// Rows appended to stop_times.txt on write.
    pub extra_stop_times: Vec<Vec<String>>,
    source: Source,
}

const STOP_TIMES: &str = "stop_times.txt";

impl Feed {
    pub fn open(path: &Path) -> Result<Feed> {
        let mut feed = Feed {
            tables: BTreeMap::new(),
            other_files: BTreeMap::new(),
            stop_times_headers: vec![],
            extra_stop_times: vec![],
            source: Source::None,
        };
        if path.is_dir() {
            for e in std::fs::read_dir(path)? {
                let p = e?.path();
                if !p.is_file() {
                    continue;
                }
                let name = p.file_name().unwrap().to_string_lossy().to_string();
                if name == STOP_TIMES {
                    continue;
                }
                if name.ends_with(".txt") {
                    feed.tables
                        .insert(name, Table::from_reader(File::open(&p)?)?);
                } else {
                    feed.other_files.insert(name, std::fs::read(&p)?);
                }
            }
            feed.source = Source::Dir(path.to_path_buf());
        } else {
            let mut ar = zip::ZipArchive::new(File::open(path)?)?;
            for i in 0..ar.len() {
                let mut f = ar.by_index(i)?;
                if f.is_dir() {
                    continue;
                }
                let name = f.name().rsplit('/').next().unwrap().to_string();
                if name == STOP_TIMES {
                    continue;
                }
                if name.ends_with(".txt") {
                    feed.tables.insert(name, Table::from_reader(&mut f)?);
                } else {
                    let mut buf = vec![];
                    f.read_to_end(&mut buf)?;
                    feed.other_files.insert(name, buf);
                }
            }
            feed.source = Source::Zip(path.to_path_buf());
        }
        feed.scan_stop_times(|_| {})?; // fills headers
        Ok(feed)
    }

    pub fn table(&self, name: &str) -> Result<&Table> {
        self.tables
            .get(name)
            .ok_or_else(|| FixError::Other(format!("missing {name}")))
    }
    pub fn table_mut(&mut self, name: &str) -> Result<&mut Table> {
        self.tables
            .get_mut(name)
            .ok_or_else(|| FixError::Other(format!("missing {name}")))
    }

    fn with_stop_times<R>(&self, f: impl FnOnce(&mut dyn Read) -> Result<R>) -> Result<Option<R>> {
        match &self.source {
            Source::None => Ok(None),
            Source::Dir(d) => {
                let p = d.join(STOP_TIMES);
                if !p.exists() {
                    return Ok(None);
                }
                Ok(Some(f(&mut BufWriterless(File::open(p)?))?))
            }
            Source::Zip(p) => {
                let mut ar = zip::ZipArchive::new(File::open(p)?)?;
                let names: Vec<String> = ar.file_names().map(str::to_string).collect();
                let Some(n) = names
                    .into_iter()
                    .find(|n| n.rsplit('/').next() == Some(STOP_TIMES))
                else {
                    return Ok(None);
                };
                let mut z = ar.by_name(&n)?;
                Ok(Some(f(&mut z)?))
            }
        }
    }

    /// Stream every original stop_times record through `f` (also fills the header list).
    pub fn scan_stop_times(&mut self, mut f: impl FnMut(&csv::StringRecord)) -> Result<()> {
        let mut headers = self.stop_times_headers.clone();
        self.with_stop_times(|r| {
            let mut rdr = csv::ReaderBuilder::new().flexible(true).from_reader(r);
            headers = rdr
                .headers()?
                .iter()
                .map(|h| h.trim_start_matches('\u{feff}').to_string())
                .collect();
            let mut rec = csv::StringRecord::new();
            while rdr.read_record(&mut rec)? {
                f(&rec);
            }
            Ok(())
        })?;
        self.stop_times_headers = headers;
        Ok(())
    }

    /// Load the stop_times of the given trips, sorted by stop_sequence.
    pub fn load_stop_times(
        &mut self,
        trips: &HashSet<String>,
    ) -> Result<HashMap<String, Vec<Vec<String>>>> {
        let ti = self
            .stop_times_headers
            .iter()
            .position(|h| h == "trip_id")
            .unwrap_or(0);
        let si = self
            .stop_times_headers
            .iter()
            .position(|h| h == "stop_sequence")
            .unwrap_or(4);
        let mut out: HashMap<String, Vec<Vec<String>>> = HashMap::new();
        self.scan_stop_times(|rec| {
            if let Some(t) = rec.get(ti)
                && trips.contains(t)
            {
                out.entry(t.to_string())
                    .or_default()
                    .push(rec.iter().map(str::to_string).collect());
            }
        })?;
        for v in out.values_mut() {
            v.sort_by_key(|r| r[si].parse::<i64>().unwrap_or(0));
        }
        Ok(out)
    }

    pub fn write_zip(&mut self, path: &Path) -> Result<()> {
        let mut zw = zip::ZipWriter::new(BufWriter::new(File::create(path)?));
        let opts = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        for (name, t) in &self.tables {
            zw.start_file(name.as_str(), opts)?;
            t.write(&mut zw)?;
        }
        for (name, data) in &self.other_files {
            zw.start_file(name.as_str(), opts)?;
            zw.write_all(data)?;
        }
        zw.start_file(STOP_TIMES, opts)?;
        self.write_stop_times(&mut zw)?;
        zw.finish()?;
        Ok(())
    }

    pub fn write_dir(&mut self, dir: &Path) -> Result<()> {
        std::fs::create_dir_all(dir)?;
        for (name, t) in &self.tables {
            t.write(BufWriter::new(File::create(dir.join(name))?))?;
        }
        for (name, data) in &self.other_files {
            std::fs::write(dir.join(name), data)?;
        }
        let mut w = BufWriter::new(File::create(dir.join(STOP_TIMES))?);
        self.write_stop_times(&mut w)?;
        Ok(())
    }

    fn write_stop_times<W: Write>(&mut self, w: W) -> Result<()> {
        let mut wr = csv::Writer::from_writer(w);
        wr.write_record(&self.stop_times_headers)?;
        let mut err = None;
        let hdrs = self.stop_times_headers.len();
        self.scan_stop_times(|rec| {
            if err.is_none()
                && let Err(e) = wr.write_record(rec)
            {
                err = Some(e);
            }
        })?;
        if let Some(e) = err {
            return Err(e.into());
        }
        for r in &self.extra_stop_times {
            debug_assert_eq!(r.len(), hdrs);
            wr.write_record(r)?;
        }
        wr.flush()?;
        Ok(())
    }

    /// Build a feed in memory from tables (tests). stop_times given as a Table, held as extra rows.
    pub fn from_tables(tables: BTreeMap<String, Table>, stop_times: Table) -> Feed {
        Feed {
            tables,
            other_files: BTreeMap::new(),
            stop_times_headers: stop_times.headers,
            extra_stop_times: stop_times.rows,
            source: Source::None,
        }
    }

    /// All stop_times rows of the given trips including appended ones (for checks).
    pub fn all_stop_times_for(
        &mut self,
        trips: &HashSet<String>,
    ) -> Result<HashMap<String, Vec<Vec<String>>>> {
        let mut m = self.load_stop_times(trips)?;
        let ti = self
            .stop_times_headers
            .iter()
            .position(|h| h == "trip_id")
            .unwrap_or(0);
        let si = self
            .stop_times_headers
            .iter()
            .position(|h| h == "stop_sequence")
            .unwrap_or(4);
        for r in &self.extra_stop_times {
            if trips.contains(&r[ti]) {
                m.entry(r[ti].clone()).or_default().push(r.clone());
            }
        }
        for v in m.values_mut() {
            v.sort_by_key(|r| r[si].parse::<i64>().unwrap_or(0));
        }
        Ok(m)
    }

    pub fn read_cursor(bytes: Vec<u8>) -> Result<Table> {
        Table::from_reader(Cursor::new(bytes))
    }
}

struct BufWriterless(File);
impl Read for BufWriterless {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.0.read(buf)
    }
}
