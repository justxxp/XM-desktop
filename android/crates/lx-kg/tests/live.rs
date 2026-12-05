//! Live tests against the real Kugou API. Run with `-- --nocapture` to see samples.

use lx_core::MusicInfo;
use lx_kg as kg;

fn show(m: &MusicInfo) {
    let q: Vec<String> =
        m.meta.qualitys.iter().map(|q| format!("{}:{}", q.ty, q.size.as_deref().unwrap_or("?"))).collect();
    println!(
        "  {} | {} - {} | {} | {} | album={} ({:?}) | hash={:?} aaid={:?} | {} | pic={:?}",
        m.id,
        m.name,
        m.singer,
        m.interval.as_deref().unwrap_or("-"),
        m.meta.song_id,
        m.meta.album_name,
        m.meta.album_id,
        m.meta.hash,
        m.meta.album_audio_id,
        q.join(","),
        m.meta.pic_url,
    );
}

fn check_song(m: &MusicInfo) {
    assert!(!m.name.is_empty() && !m.singer.is_empty(), "name/singer: {m:?}");
    assert!(!m.name.contains("&amp;") && !m.singer.contains("&amp;"));
    let iv = m.interval.as_deref().unwrap_or("");
    assert!(iv.len() >= 5 && iv.as_bytes()[2] == b':', "interval {iv:?}");
    assert!(m.meta.hash.as_deref().is_some_and(|h| h.len() == 32), "hash {:?}", m.meta.hash);
    assert!(!m.meta.qualitys.is_empty(), "qualitys");
    assert!(m.meta.qualitys.iter().all(|q| q.hash.as_deref().is_some_and(|h| !h.is_empty())));
}

#[tokio::test]
async fn search_and_lyric() {
    let res = kg::search("周杰伦", 1, 20).await.expect("search");
    println!("search: {} songs, total {}, pages {}", res.list.len(), res.total, res.all_page);
    res.list.iter().take(5).for_each(show);
    assert!(res.list.len() >= 5);
    res.list.iter().for_each(check_song);

    let page2 = kg::search("周杰伦", 2, 20).await.expect("search page 2");
    assert!(!page2.list.is_empty());
    assert_ne!(page2.list[0].id, res.list[0].id);

    let song = res.list.iter().find(|m| m.name.contains("晴天")).unwrap_or(&res.list[0]);
    let ly = kg::lyric(song).await.expect("lyric");
    let timed = ly.lyric.lines().filter(|l| l.starts_with("[0") || l.starts_with("[1")).count();
    println!("lyric of {}: {} timed lines", song.name, timed);
    ly.lyric.lines().take(10).for_each(|l| println!("  {l}"));
    if let Some(lx) = &ly.lxlyric {
        println!("  lxlyric: {}", lx.lines().find(|l| l.contains('<')).unwrap_or(""));
    }
    println!(
        "  tlyric: {:?} rlyric: {:?}",
        ly.tlyric.as_ref().map(|t| t.lines().count()),
        ly.rlyric.as_ref().map(|t| t.lines().count())
    );
    assert!(timed >= 10);
    assert!(ly.lxlyric.as_deref().is_some_and(|l| l.contains("<")));

    let mut bare = song.clone();
    bare.meta.pic_url = None;
    let pic = kg::pic(&bare).await.expect("pic");
    println!("pic: {pic:?} -> {}", kg::resize_pic(pic.as_deref().unwrap_or(""), 600));
    assert!(pic.is_some_and(|p| p.starts_with("http") && !p.contains("{size}")));
}

#[tokio::test]
async fn lyric_with_translation() {
    // English songs on kg usually carry a 中文 translation in the KRC language tag.
    let res = kg::search("Taylor Swift Love Story", 1, 10).await.expect("search");
    let song = &res.list[0];
    let ly = kg::lyric(song).await.expect("lyric");
    println!(
        "{} - {}: lyric {} lines, tlyric {:?}",
        song.name,
        song.singer,
        ly.lyric.lines().count(),
        ly.tlyric.as_deref().and_then(|t| t.lines().nth(3))
    );
    assert!(ly.lyric.lines().count() >= 10);
}

#[tokio::test]
async fn suggestions() {
    let hot = kg::hot_search().await.expect("hot");
    println!("hot: {} {:?}", hot.len(), &hot[..hot.len().min(8)]);
    assert!(!hot.is_empty());
    let tips = kg::tip_search("周杰").await.expect("tips");
    println!("tips: {tips:?}");
    assert!(!tips.is_empty());
}

#[tokio::test]
async fn leaderboards() {
    let boards = kg::leaderboards().await.expect("boards");
    println!("boards: {}", boards.len());
    boards.iter().take(4).for_each(|b| println!("  {} {} {} {:?}", b.id, b.name, b.bangid, b.pic));
    assert!(!boards.is_empty());
    let list = kg::leaderboard_list(&boards[0].bangid, 1).await.expect("board list");
    println!("{}: {} songs, total {}, limit {}", boards[0].name, list.list.len(), list.total, list.limit);
    list.list.iter().take(3).for_each(show);
    assert!(list.list.len() >= 10);
    list.list.iter().for_each(check_song);
    let p2 = kg::leaderboard_list(&boards[0].bangid, 2).await.expect("board page 2");
    println!("page 2: {} songs", p2.list.len());
}

#[tokio::test]
async fn songlists() {
    let sorts = kg::songlist_sorts();
    assert_eq!(sorts[0].id, "5");
    let tags = kg::songlist_tags().await.expect("tags");
    println!("hot tags: {:?}", tags.hot_tag.iter().map(|t| format!("{}={}", t.id, t.name)).collect::<Vec<_>>());
    for g in &tags.tags {
        println!(
            "  {}: {}",
            g.name,
            g.list.iter().take(6).map(|t| format!("{}={}", t.id, t.name)).collect::<Vec<_>>().join(" ")
        );
    }
    assert!(!tags.tags.is_empty() && !tags.hot_tag.is_empty());

    let page = kg::songlist_list(&sorts[0].id, "", 1).await.expect("songlist list");
    println!("songlists: {} cards, total {}, limit {}", page.list.len(), page.total, page.limit);
    page.list.iter().take(3).for_each(|s| {
        println!("  {} | {} | {} | {} | {:?} | {:?} | {}", s.id, s.name, s.author, s.play_count, s.total, s.time, s.img)
    });
    assert!(!page.list.is_empty());

    let tagged = kg::songlist_list("6", &tags.tags[0].list[1].id, 2).await.expect("tagged list");
    println!("tag {} page 2: {} cards", tags.tags[0].list[1].name, tagged.list.len());
    assert!(!tagged.list.is_empty());

    let t0 = std::time::Instant::now();
    let detail = kg::songlist_detail(&page.list[0].id, 1).await.expect("detail");
    println!(
        "detail {} ({:?}): {} songs in {:?} | img {} | desc {:?}",
        detail.info.name,
        page.list[0].id,
        detail.list.len(),
        t0.elapsed(),
        detail.info.img,
        detail.info.desc.as_deref().map(|d| d.chars().take(40).collect::<String>())
    );
    detail.list.iter().take(3).for_each(show);
    assert!(!detail.list.is_empty());
    detail.list.iter().for_each(check_song);
}
