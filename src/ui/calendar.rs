//! When the files below a folder were modified, as a bar on a calendar: braille dots over years,
//! over months when they all fit, or over the days of a single month.
use super::*;
use super::stats::Click;
use crate::search::{DAYS, When};
use std::collections::BTreeMap;

const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
/// Columns a month needs for its two letters.
const MONTH_MIN: usize = 2;
/// Columns a year needs: a line and its number.
const YEAR_MIN: usize = 5;

/// The bar of `days` (files per day, [`DAYS`] a month, since January 1970), dots as high as
/// the most files at one place; over `months` months from `from`.
fn dots(days: &BTreeMap<u32, u32>, from: usize, months: usize, width: usize) -> String {
    let (n, all) = (width * 2, months * DAYS);
    let mut counts = vec![0u32; n];
    for (&i, &c) in days.range((from * DAYS) as u32..((from + months) * DAYS) as u32) {
        let i = i as usize - from * DAYS;
        // (a day wider than a dot fills all of its dots)
        let (a, b) = (i * n / all, (i + 1) * n / all);
        for x in &mut counts[a..b.max(a + 1)] {
            *x += c;
        }
    }
    let most = counts.iter().copied().max().unwrap_or(1).max(1);
    let high = |c: u32| (c as usize * 4).div_ceil(most as usize);
    // from the bottom up
    const LEFT: [u32; 4] = [0x40, 0x04, 0x02, 0x01];
    const RIGHT: [u32; 4] = [0x80, 0x20, 0x10, 0x08];
    counts
        .chunks(2)
        .map(|c| {
            let bits = LEFT[..high(c[0])].iter().chain(&RIGHT[..high(c[1])]).sum::<u32>();
            char::from_u32(0x2800 + bits).unwrap_or(' ')
        })
        .collect()
}

/// Texts at columns; what doesn't fit before the next one is left out (its first
/// character, the line, stays).
fn axis(labels: &[(usize, String)], width: usize) -> String {
    let mut row = vec![' '; width];
    for (k, (x, text)) in labels.iter().enumerate() {
        let room = labels.get(k + 1).map_or(width, |l| l.0).saturating_sub(*x);
        let n = if text.chars().count() <= room { room } else { 1 };
        for (cell, c) in row.iter_mut().skip(*x).zip(text.chars().take(n)) {
            *cell = c;
        }
    }
    row.into_iter().collect()
}

/// The bar and its calendar in `width` columns; a click on a year or month is its
/// filter in the search. Nothing without dates.
pub(super) fn calendar(days: &BTreeMap<u32, u32>, width: usize) -> (Vec<Line<'static>>, Vec<Click>) {
    let (Some((&first, _)), Some((&last, _))) = (days.first_key_value(), days.last_key_value()) else { return Default::default() };
    if width < YEAR_MIN {
        return Default::default();
    }
    let (mut from, mut to) = (first as usize / DAYS, last as usize / DAYS + 1);
    let by_month = (to - from) * MONTH_MIN <= width;
    if !by_month {
        // whole years
        (from, to) = (from / 12 * 12, to.div_ceil(12) * 12);
    }
    let months = to - from;
    let at = |m: usize| (m - from) * width / months;
    // where years begin (the first one also in its middle)
    let years: Vec<(usize, usize)> = (from / 12..to.div_ceil(12)).map(|y| (at((y * 12).max(from)), 1970 + y)).collect();
    let mut rows: Vec<String> = Vec::new();
    if months == 1 {
        let day = |d: usize| ((d - 1) * width / DAYS, format!("│{d}"));
        rows.push(axis(&[1, 8, 15, 22, 29].map(day), width));
        rows.push(axis(&[(0, format!("│{} {}", MONTHS[from % 12], years[0].1))], width));
    } else if by_month {
        // (three letters where every month has room for them and a space)
        let letters = if width / months >= 4 { 3 } else { 2 };
        rows.push(axis(&(from..to).map(|m| (at(m), MONTHS[m % 12][..letters].to_string())).collect::<Vec<_>>(), width));
        rows.push(axis(&years.iter().map(|(x, y)| (*x, format!("│{y}"))).collect::<Vec<_>>(), width));
    } else {
        // every year, or every 2nd, 5th, … when they are too narrow
        let step = [1, 2, 5, 10, 20, 50, 100].into_iter().find(|s| s * 12 * width / months >= YEAR_MIN).unwrap_or(200);
        rows.push(axis(&years.iter().filter(|(_, y)| y % step == 0).map(|(x, y)| (*x, format!("│{y}"))).collect::<Vec<_>>(), width));
    }
    let mut lines = vec![Line::styled(dots(days, from, months, width), fg(TEAL))];
    let dim = fg(blend(TEXT, BASE, 0.45));
    for (k, row) in rows.into_iter().enumerate() {
        // months side by side: every other one a little brighter
        let line = if k == 0 && by_month && months > 1 {
            let chars: Vec<char> = row.chars().collect();
            let part = |m: usize| Span::styled(chars[at(m)..at(m + 1)].iter().collect::<String>(), if m % 2 == 0 { dim } else { fg(blend(TEXT, BASE, 0.65)) });
            Line::from((from..to).map(part).collect::<Vec<_>>())
        } else {
            Line::styled(row, dim)
        };
        lines.push(line);
    }
    // (a single month: that is every file)
    let mut clicks: Vec<Click> = Vec::new();
    let mut click = |rows: std::ops::Range<u16>, a: usize, b: usize, w: When| {
        clicks.extend(rows.filter(|_| b > a).map(|r| (r, Some((a as u16, (b - a) as u16)), Facet::Date(w))));
    };
    if by_month && months > 1 {
        (from..to).for_each(|m| click(0..2, at(m), at(m + 1), When::Month(m)));
    }
    if months > 1 {
        let rows = if by_month { 2..3 } else { 0..2 };
        for (k, &(x, y)) in years.iter().enumerate() {
            click(rows.clone(), x, years.get(k + 1).map_or(width, |n| n.0), When::Year(y));
        }
    }
    (lines, clicks)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn days(at: &[(usize, usize, usize, u32)]) -> BTreeMap<u32, u32> {
        at.iter().map(|&(y, m, d, n)| ((((y - 1970) * 12 + m - 1) * DAYS + d - 1) as u32, n)).collect()
    }

    fn text(at: &[(usize, usize, usize, u32)], width: usize) -> Vec<String> {
        let (lines, clicks) = calendar(&days(at), width);
        for (r, x, _) in &clicks {
            let (x, w) = x.unwrap();
            assert!((*r as usize) < lines.len() && (x + w) as usize <= width);
        }
        assert!(lines.iter().all(|l| l.width() == width), "{lines:?}");
        lines.iter().map(|l| l.to_string()).collect()
    }

    #[test]
    fn the_scale_follows_the_dates() {
        // years: from the first January to the last December
        let t = text(&[(2022, 3, 1, 1), (2024, 12, 31, 4)], 30);
        assert_eq!(t[1], "│2022     │2023     │2024     ");
        assert!(t[0].starts_with(' ') || t[0].starts_with('\u{2800}'));
        assert!(t[0].ends_with('⢸'), "the last day, the most: {:?}", t[0]);
        // a few months: their letters, the years below
        let t = text(&[(2025, 11, 3, 2), (2026, 2, 9, 1)], 24);
        assert_eq!(t[1], "Nov   Dec   Jan   Feb   ");
        assert_eq!(t[2], "│2025       │2026       ");
        let t = text(&[(2025, 1, 3, 2), (2026, 2, 9, 1)], 28);
        assert_eq!(t[1], "JaFeMaApMaJuJuAuSeOcNoDeJaFe");
        assert!(t[2].starts_with("│2025") && t[2].ends_with("│   "), "no room for 2026: {:?}", t[2]);
        // one month: its days
        let t = text(&[(2025, 6, 1, 1), (2025, 6, 30, 1)], 31);
        assert_eq!(t[1], "│1     │8     │15    │22    │29");
        assert!(t[2].starts_with("│Jun 2025"));
        assert_eq!(t[0].chars().filter(|c| *c == '⣿').count(), 2, "a day fills its cell");
        // decades: every 5th or 10th year
        let t = text(&[(1980, 1, 1, 1), (2026, 1, 1, 9)], 30);
        assert!(t[1].contains("│1980") && t[1].contains("│2000") && !t[1].contains("│1981"), "{:?}", t[1]);
        // nothing dated, or no room: nothing
        assert!(calendar(&days(&[]), 30).0.is_empty() && calendar(&days(&[(2025, 1, 1, 1)]), 3).0.is_empty());
        for w in 5..80 {
            text(&[(1999, 5, 1, 1), (2026, 1, 1, 9)], w);
            text(&[(2025, 11, 30, 1), (2026, 1, 1, 9)], w);
        }
    }

    #[test]
    fn a_click_is_a_year_or_a_month() {
        let (_, clicks) = calendar(&days(&[(2022, 3, 1, 1), (2024, 12, 31, 4)]), 30);
        assert!(clicks.contains(&(0, Some((10, 10)), Facet::Date(When::Year(2023)))));
        let (_, clicks) = calendar(&days(&[(2025, 11, 3, 2), (2026, 2, 9, 1)]), 24);
        assert!(clicks.contains(&(1, Some((6, 6)), Facet::Date(When::Month((2025 - 1970) * 12 + 11)))));
        assert!(clicks.contains(&(2, Some((12, 12)), Facet::Date(When::Year(2026)))));
        assert!(calendar(&days(&[(2025, 6, 1, 1)]), 30).1.is_empty());
    }
}
