//! Which files an archive has for a market, and how large they are.
//!
//! Binance's bucket lists names with sizes, five hundred files in an answer. Bybit has a page of
//! names for each market, and says sizes one by one. Gate and OKX have no list to be asked for
//! without their trading hosts: each file is asked about by itself.

use std::collections::HashSet;
use std::sync::atomic::AtomicBool;

use super::File;
use super::web::{Halt, Line, aside};
use crate::fetch::venue_caps::BulkRoute;

/// The bucket behind Binance's archive host; the host itself does not list.
const BUCKET: &str = "s3-ap-northeast-1.amazonaws.com";
const BUCKET_LIST: &str =
    "https://s3-ap-northeast-1.amazonaws.com/data.binance.vision?delimiter=/&prefix=";

/// Files of a plan whose size is asked for, spread over it evenly, where a list does not tell; the
/// rest count as heavy for their time. For thirty coins and the month of November 2026 on Bybit the
/// sum came out 11 % above the true one.
const WEIGHED: usize = 8;

/// A file the archive has, with its size where that came along.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Held {
    pub bytes: Option<u64>,
}

/// The files of one market.
pub(super) struct Index<'a> {
    line: &'a Line,
    route: BulkRoute,
    /// The market's name as an address spells it.
    market: String,
    stop: &'a AtomicBool,
    /// Bybit's page of names, once read.
    page: Option<HashSet<String>>,
}

/// A name as it goes into an address: some coins are named in Chinese.
pub(super) fn escaped(name: &str) -> String {
    let byte = |byte: u8| match byte {
        b'0'..=b'9' | b'A'..=b'Z' | b'a'..=b'z' | b'_' | b'-' | b'.' => {
            char::from(byte).to_string()
        }
        _ => format!("%{byte:02X}"),
    };
    name.bytes().map(byte).collect()
}

impl<'a> Index<'a> {
    pub fn new(line: &'a Line, route: BulkRoute, market: &str, stop: &'a AtomicBool) -> Self {
        Self {
            line,
            route,
            market: escaped(market),
            stop,
            page: None,
        }
    }

    pub fn market(&self) -> &str {
        &self.market
    }

    /// Which of the files the archive has.
    ///
    /// Args:
    ///     urls: Addresses of one kind, months or days, in the order of time.
    ///
    /// Returns:
    ///     An answer for each, `None` where there is no such file.
    pub fn find(&mut self, urls: &[String]) -> Result<Vec<Option<Held>>, Halt> {
        if urls.is_empty() {
            return Ok(Vec::new());
        }
        match self.route {
            BulkRoute::BinanceUm | BulkRoute::BinanceCm | BulkRoute::BinanceSpot => {
                self.listed(urls)
            }
            BulkRoute::BybitTrading | BulkRoute::BybitSpot => self.on_page(urls),
            BulkRoute::GateFutures
            | BulkRoute::GateSpot
            | BulkRoute::OkxSwap
            | BulkRoute::OkxSpot => self.asked(urls),
        }
    }

    /// Ask for the sizes of a plan's files where they are not known yet, of a few of them if there
    /// are many. A file that is gone by now or refused keeps its place: reading it will say so.
    pub fn weigh(&self, files: &mut [&mut File]) -> Result<(), Halt> {
        let unknown: Vec<usize> = (0..files.len())
            .filter(|&at| files[at].bytes.is_none())
            .collect();
        let asked = unknown.len().min(WEIGHED);
        for n in 0..asked {
            // The middles of `asked` equal parts.
            let file = &mut files[unknown[(2 * n + 1) * unknown.len() / (2 * asked)]];
            file.bytes = match self.size(&file.url) {
                Err(Halt::Refused(_) | Halt::Damaged(_)) => None,
                size => size?,
            };
        }
        Ok(())
    }

    fn size(&self, url: &str) -> Result<Option<u64>, Halt> {
        let (line, host, url) = (self.line.clone(), self.route.host(), url.to_owned());
        aside(self.stop, move |gone| line.size(host, &url, gone))
    }

    fn text(&self, host: &'static str, url: String) -> Result<Option<String>, Halt> {
        let line = self.line.clone();
        aside(self.stop, move |gone| line.text(host, &url, gone))
    }

    /// Ask about the files one by one.
    ///
    /// Of a long row of OKX's days not every one is asked about: a day that is not there takes its
    /// host a second to say so, and fifty coins over 24 days each took half a minute. A coin's days
    /// go on from its listing to its end, so it is enough to find the ends of the row, the newest
    /// among the last three: it may not be out yet. A day that is missing in between after all is a
    /// gap when it is read.
    fn asked(&self, urls: &[String]) -> Result<Vec<Option<Held>>, Halt> {
        let ask = |url: &String| -> Result<Option<Held>, Halt> {
            Ok(self.size(url)?.map(|bytes| Held { bytes: Some(bytes) }))
        };
        let okx = matches!(self.route, BulkRoute::OkxSwap | BulkRoute::OkxSpot);
        // A month that is not there is made up for by its days, so of months each is asked about.
        let okx = okx && urls.first().is_some_and(|url| url.contains("/daily/"));
        if !okx || urls.len() <= WEIGHED {
            return urls.iter().map(ask).collect();
        }
        let mut found = vec![None; urls.len()];
        found[0] = ask(&urls[0])?;
        let mut last = urls.len() - 1;
        found[last] = ask(&urls[last])?;
        while found[last].is_none() && last > urls.len() - 3 {
            last -= 1;
            found[last] = ask(&urls[last])?;
        }
        let (there, here) = (found[0].is_some(), found[last].is_some());
        // Where the row begins or ends inside: `one` is like the first day, `other` like the last.
        let (mut one, mut other) = (0, last);
        while there != here && other - one > 1 {
            let middle = usize::midpoint(one, other);
            found[middle] = ask(&urls[middle])?;
            match found[middle].is_some() == there {
                true => one = middle,
                false => other = middle,
            }
        }
        let held = match (there, here) {
            (true, true) => 0..=last,
            (true, false) => 0..=one,
            (false, true) => other..=last,
            (false, false) => return Ok(found),
        };
        for at in held {
            found[at] = found[at].or(Some(Held { bytes: None }));
        }
        Ok(found)
    }

    /// Look the files up in the bucket's list, from the first of them to the last.
    fn listed(&self, urls: &[String]) -> Result<Vec<Option<Held>>, Halt> {
        let root = format!("https://{}/", self.route.host());
        let key = |url: &str| url.trim_start_matches(&root).to_owned();
        let keys: Vec<String> = urls.iter().map(|url| key(url)).collect();
        let (first, last) = (&keys[0], &keys[keys.len() - 1]);
        let folder = &first[..=first.rfind('/').unwrap_or(0)];
        let mut found = vec![None; keys.len()];
        // The list begins after the marker.
        let mut marker = first.trim_end_matches(".zip").to_owned();
        loop {
            let url = format!("{BUCKET_LIST}{folder}&marker={marker}");
            let text = self.text(BUCKET, url)?.unwrap_or_default();
            // No files is an answer; no list is not one.
            if !text.contains("<ListBucketResult") {
                return Err(Halt::Damaged(
                    "the archive gave no list of its files".into(),
                ));
            }
            let mut at_last = None;
            for (name, bytes) in entries(&text) {
                let name = name.split('/').map(escaped).collect::<Vec<_>>().join("/");
                if let Some(at) = keys.iter().position(|key| *key == name) {
                    found[at] = Some(Held { bytes });
                }
                at_last = Some(name);
            }
            match at_last {
                Some(name) if name < *last && text.contains("<IsTruncated>true<") => marker = name,
                _ => return Ok(found),
            }
        }
    }

    /// Look the files up on the market's page of names.
    fn on_page(&mut self, urls: &[String]) -> Result<Vec<Option<Held>>, Halt> {
        if self.page.is_none() {
            let folder = urls[0].rfind('/').map_or("", |at| &urls[0][..=at]);
            let text = self.text(self.route.host(), folder.to_owned())?;
            // A coin that was never traded has no page; a page without its files is none.
            let names = text.as_deref().unwrap_or_default().split("href=\"").skip(1);
            let names = names.filter_map(|rest| rest.split('"').next());
            let names: HashSet<String> = (names.filter(|name| name.starts_with(&self.market)))
                .map(str::to_owned)
                .collect();
            if text.is_some() && names.is_empty() {
                return Err(Halt::Damaged(
                    "the archive gave no list of its files".into(),
                ));
            }
            self.page = Some(names);
        }
        let page = self.page.as_ref();
        let has = |url: &String| {
            let name = url.rsplit('/').next().unwrap_or_default();
            page.is_some_and(|page| page.contains(name))
        };
        let held = |url| has(url).then_some(Held { bytes: None });
        Ok(urls.iter().map(held).collect())
    }
}

/// The names and sizes of a bucket's list.
fn entries(text: &str) -> impl Iterator<Item = (&str, Option<u64>)> {
    let between = |text, open: &str, close: &str| -> Option<&str> {
        let (_, rest) = str::split_once(text, open)?;
        Some(rest.split_once(close)?.0)
    };
    (text.split("<Contents>").skip(1)).filter_map(move |entry| {
        let bytes = between(entry, "<Size>", "</Size>").and_then(|size| size.parse().ok());
        Some((between(entry, "<Key>", "</Key>")?, bytes))
    })
}

#[cfg(test)]
mod tests;
