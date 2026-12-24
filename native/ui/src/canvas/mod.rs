//! The node canvas, apart from how it is drawn: geometry (view, curves) and the board (blocks, links,
//! selection, gestures, undo). `pages/canvas.rs` draws it with GPUI.

pub mod bends;
pub mod board;
pub mod flow;
pub mod geom;
pub mod groups;
pub mod lines;
pub mod notes;
pub mod real;
pub mod relay;
pub mod stack;
pub mod walk;
pub mod way;

#[cfg(test)]
use board::{Board, Kind, Status};

/// A small board like a real one: two cards, an IF with rules, ways out.
#[cfg(test)]
pub fn demo() -> Board {
    let mut b = Board::default();
    let mixed = b.add(Kind::Inbound, "혼합 프록시", "mixed · 127.0.0.1:7890", (0.0, 0.0), &[], &["보낼 곳"]);
    let http = b.add(Kind::Inbound, "HTTP", "http · 0.0.0.0:8080", (0.0, 200.0), &[], &["보낼 곳"]);
    let rule =
        b.add(Kind::Router, "IF 규칙", "규칙 3개", (360.0, 60.0), &["들어옴"], &["한국 사이트", "광고", "그 밖"]);
    let direct = b.add(Kind::Outbound, "직접 연결", "direct", (760.0, -80.0), &["들어옴"], &[]);
    let block = b.add(Kind::Outbound, "차단", "block", (760.0, 80.0), &["들어옴"], &[]);
    let tokyo = b.add(Kind::Outbound, "도쿄", "vless · reality", (760.0, 240.0), &["들어옴"], &["경유"]);
    let relay = b.add(Kind::Outbound, "중계 서버", "shadowsocks", (1120.0, 240.0), &["들어옴"], &[]);
    b.nodes.iter_mut().find(|n| n.id == block).unwrap().status = Status::Stopped;
    b.nodes.iter_mut().find(|n| n.id == relay).unwrap().status = Status::Error;
    for (from, to) in
        [((mixed, 0), (rule, 0)), ((http, 0), (rule, 0)), ((rule, 0), (direct, 0)), ((rule, 1), (block, 0))]
    {
        b.connect(from, to);
    }
    b.connect((rule, 2), (tokyo, 0));
    b.connect((tokyo, 0), (relay, 0));
    for (i, l) in b.links.iter_mut().enumerate() {
        l.rate = [180_000.0, 40_000.0, 900_000.0, 0.0, 2_400_000.0, 2_400_000.0][i % 6];
    }
    b
}
