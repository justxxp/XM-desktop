//! Live tests against Migu's real API. Run with `-- --nocapture` to see samples.

use lx_core::MusicInfo;

fn show(m: &MusicInfo) -> String {
    let q: Vec<String> = m.meta.qualitys.iter().map(|q| format!("{}:{}", q.ty, q.size.clone().unwrap_or_default())).collect();
    format!(
        "{} | {} - {} | {} | album={} ({:?}) | cid={:?} | pic={:?} | mrc={} | [{}]",
        m.id,
        m.name,
        m.singer,
        m.interval.clone().unwrap_or_default(),
        m.meta.album_name,
        m.meta.album_id,
        m.meta.copyright_id,
        m.meta.pic_url,
        m.meta.mrc_url.is_some(),
        q.join(" ")
    )
}

async fn first_search_song() -> MusicInfo {
    let r = lx_mg::search("周杰伦", 1, 20).await.expect("search");
    r.list.into_iter().find(|m| m.name.contains("晴天") || m.name.contains("地盘")).unwrap_or_else(|| panic!("no song"))
}

#[tokio::test]
async fn search() {
    let r = lx_mg::search("周杰伦", 1, 20).await.expect("search");
    println!("search total={} all_page={} got={}", r.total, r.all_page, r.list.len());
    for m in r.list.iter().take(5) {
        println!("  {}", show(m));
    }
    assert!(r.list.len() >= 5);
    for m in &r.list {
        assert!(!m.name.is_empty() && !m.singer.is_empty(), "{}", show(m));
        assert!(m.interval.is_some(), "{}", show(m));
        assert!(!m.meta.qualitys.is_empty(), "{}", show(m));
        assert!(m.meta.copyright_id.is_some(), "{}", show(m));
    }
    let p2 = lx_mg::search("周杰伦", 2, 20).await.expect("search p2");
    assert!(p2.list.iter().all(|m| !r.list.iter().any(|a| a.id == m.id)), "page 2 repeats page 1");
}

#[tokio::test]
async fn lyric_from_search() {
    let song = first_search_song().await;
    let l = lx_mg::lyric(&song).await.expect("lyric");
    let timed = l.lyric.lines().filter(|x| x.starts_with('[') && x.as_bytes().get(1).is_some_and(u8::is_ascii_digit)).count();
    println!("lyric of {}: {} timed lines, tlyric={}, lxlyric={}", song.name, timed, l.tlyric.is_some(), l.lxlyric.is_some());
    for line in l.lyric.lines().skip(4).take(3) {
        println!("  lrc: {line}");
    }
    if let Some(lx) = &l.lxlyric {
        for line in lx.lines().skip(4).take(2) {
            println!("  lx:  {line}");
        }
    }
    assert!(timed >= 10);
}

#[tokio::test]
async fn lyric_with_translation() {
    // Charts carry mrcUrl/trcUrl directly; 免费热歌榜 had English songs with trc.
    let r = lx_mg::leaderboard_list("83048867", 1).await.expect("board");
    let Some(song) = r.list.iter().find(|m| m.meta.trc_url.as_deref().is_some_and(|u| !u.is_empty())) else {
        println!("no song with trcUrl in this chart today");
        return;
    };
    let l = lx_mg::lyric(song).await.expect("lyric");
    println!("trc song {}: tlyric sample {:?}", song.name, l.tlyric.as_deref().map(|t| t.lines().nth(5).unwrap_or("")));
    assert!(l.tlyric.is_some());
}

#[tokio::test]
async fn pic_when_missing() {
    let mut song = first_search_song().await;
    song.meta.pic_url = None;
    let p = lx_mg::pic(&song).await.expect("pic");
    println!("pic: {p:?}");
    assert!(p.is_some_and(|u| u.starts_with("https://")));
}

#[tokio::test]
async fn tip_and_hot_search() {
    let tips = lx_mg::tip_search("周杰").await.expect("tip");
    println!("tips: {tips:?}");
    let hot = lx_mg::hot_search().await.expect("hot");
    println!("hot ({}): {:?}", hot.len(), &hot[..hot.len().min(8)]);
    assert!(!hot.is_empty());
}

#[tokio::test]
async fn leaderboards() {
    let boards = lx_mg::leaderboards().await.expect("boards");
    for b in &boards {
        println!("  {} {} pic={:?}", b.id, b.name, b.pic);
    }
    assert!(!boards.is_empty());
    let r = lx_mg::leaderboard_list(&boards[0].bangid, 1).await.expect("board list");
    println!("{}: {} songs (total {})", boards[0].name, r.list.len(), r.total);
    for m in r.list.iter().take(3) {
        println!("  {}", show(m));
    }
    assert!(r.list.len() >= 10);
    assert!(r.list.iter().all(|m| !m.meta.qualitys.is_empty() && m.interval.is_some()));
}

#[tokio::test]
async fn songlists() {
    let tags = lx_mg::songlist_tags().await.expect("tags");
    println!("hot tags: {:?}", tags.hot_tag.iter().map(|t| format!("{}={}", t.name, t.id)).collect::<Vec<_>>());
    println!("groups: {:?}", tags.tags.iter().map(|g| format!("{}({})", g.name, g.list.len())).collect::<Vec<_>>());
    assert!(!tags.hot_tag.is_empty() && !tags.tags.is_empty());

    let sort = &lx_mg::songlist_sorts()[0];
    let page = lx_mg::songlist_list(&sort.id, "", 1).await.expect("list");
    println!("recommend: {} lists, first {:?}", page.list.len(), page.list.first());
    assert!(!page.list.is_empty());

    let tagged = lx_mg::songlist_list(&sort.id, &tags.hot_tag[0].id, 1).await.expect("tagged");
    println!("tag {}: {} lists, first {:?}", tags.hot_tag[0].name, tagged.list.len(), tagged.list.first());
    assert!(!tagged.list.is_empty());

    let d = lx_mg::songlist_detail(&page.list[0].id, 1).await.expect("detail");
    println!("detail {:?}: {} of {} songs", d.info, d.list.len(), d.total);
    for m in d.list.iter().take(3) {
        println!("  {}", show(m));
    }
    assert!(!d.list.is_empty());
    assert!(d.list.iter().any(|m| !m.meta.qualitys.is_empty() && m.meta.qualitys.iter().all(|q| q.size.is_some())));
}
