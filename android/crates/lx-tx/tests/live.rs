//! Live tests against the real QQ音乐 APIs. Run with `-- --nocapture` to see samples.

use lx_core::MusicInfo;

fn show(m: &MusicInfo) -> String {
    let q: Vec<_> = m.meta.qualitys.iter().map(|q| format!("{}={}", q.ty, q.size.as_deref().unwrap_or("?"))).collect();
    format!(
        "{} | {} - {} [{}] album={} mid={:?} id={:?} media={:?} pic={:?} q=[{}]",
        m.meta.song_id,
        m.name,
        m.singer,
        m.interval.as_deref().unwrap_or("-"),
        m.meta.album_name,
        m.meta.album_mid,
        m.meta.tx_id,
        m.meta.str_media_mid,
        m.meta.pic_url,
        q.join(",")
    )
}

fn head(s: &str, n: usize) -> String {
    s.lines().take(n).collect::<Vec<_>>().join("\n")
}

fn timed_lines(s: &str) -> usize {
    s.lines().filter(|l| l.starts_with("[0") || l.starts_with("[1")).count()
}

#[tokio::test]
async fn search_and_lyric() {
    let r = lx_tx::search("周杰伦", 1, 20).await.expect("search");
    println!("search: total={} all_page={} got={}", r.total, r.all_page, r.list.len());
    for m in r.list.iter().take(5) {
        println!("  {}", show(m));
    }
    assert!(r.list.len() >= 5);
    for m in r.list.iter().take(5) {
        assert!(!m.name.is_empty() && !m.singer.is_empty());
        assert!(m.interval.is_some() && !m.meta.qualitys.is_empty());
        assert!(m.meta.str_media_mid.is_some() && m.meta.tx_id.is_some());
    }

    let first = &r.list[0];
    let l = lx_tx::lyric(first).await.expect("lyric");
    println!("lyric of {}:\n{}", first.name, head(&l.lyric, 6));
    println!("lxlyric:\n{}", head(l.lxlyric.as_deref().unwrap_or("<none>"), 3));
    assert!(timed_lines(&l.lyric) >= 10, "too few lyric lines");

    // Without the numeric id the adapter looks it up from the songmid.
    let mut bare = first.clone();
    bare.meta.tx_id = None;
    let l2 = lx_tx::lyric(&bare).await.expect("lyric by songmid");
    assert_eq!(l.lyric, l2.lyric);

    let mut nopic = first.clone();
    nopic.meta.pic_url = None;
    println!("pic: {:?}", lx_tx::pic(&nopic).await.expect("pic"));
}

#[tokio::test]
async fn lyric_translation_and_romaji() {
    let r = lx_tx::search("Lemon 米津玄師", 1, 10).await.expect("search");
    let m = r.list.iter().find(|m| m.name.contains("Lemon")).expect("Lemon in results");
    println!("{}", show(m));
    let l = lx_tx::lyric(m).await.expect("lyric");
    println!("lyric:\n{}", head(&l.lyric, 8));
    println!("tlyric:\n{}", head(l.tlyric.as_deref().unwrap_or("<none>"), 4));
    println!("rlyric:\n{}", head(l.rlyric.as_deref().unwrap_or("<none>"), 4));
    println!("lxlyric:\n{}", head(l.lxlyric.as_deref().unwrap_or("<none>"), 3));
    assert!(timed_lines(&l.lyric) >= 10);
    assert!(l.tlyric.is_some(), "expected a translation");
}

#[tokio::test]
async fn tips_and_hot() {
    let tips = lx_tx::tip_search("周杰").await.expect("tip");
    println!("tips: {tips:?}");
    assert!(!tips.is_empty());
    let hot = lx_tx::hot_search().await.expect("hot");
    println!("hot: {:?}", &hot[..hot.len().min(10)]);
    assert!(!hot.is_empty());
}

#[tokio::test]
async fn leaderboards() {
    let boards = lx_tx::leaderboards().await.expect("boards");
    println!("boards: {}", boards.len());
    for b in boards.iter().take(4) {
        println!("  {} {} {} {:?}", b.id, b.name, b.bangid, b.pic);
    }
    assert!(!boards.is_empty());
    let list = lx_tx::leaderboard_list(&boards[0].bangid, 1).await.expect("board list");
    println!("board {} -> {} songs", boards[0].name, list.list.len());
    for m in list.list.iter().take(3) {
        println!("  {}", show(m));
    }
    assert!(list.list.len() >= 10);
    // A weekly chart and one LX lists that the PC top page does not.
    for id in ["5", "131"] {
        let l = lx_tx::leaderboard_list(id, 1).await.expect("board list");
        println!("board {id} -> {} songs", l.list.len());
        assert!(!l.list.is_empty());
    }
}

#[tokio::test]
async fn songlists() {
    let tags = lx_tx::songlist_tags().await.expect("tags");
    println!("hot tags: {:?}", tags.hot_tag.iter().map(|t| format!("{}:{}", t.id, t.name)).collect::<Vec<_>>());
    for g in &tags.tags {
        println!("  {} ({}): {:?}", g.name, g.list.len(), g.list.iter().take(4).map(|t| &t.name).collect::<Vec<_>>());
    }
    assert!(!tags.tags.is_empty());

    let sorts = lx_tx::songlist_sorts();
    for sort in &sorts {
        let page = lx_tx::songlist_list(&sort.id, "", 1).await.expect("songlist list");
        println!("sort {} -> {} of {}", sort.name, page.list.len(), page.total);
        assert!(!page.list.is_empty());
    }
    let page = lx_tx::songlist_list(&sorts[0].id, "", 1).await.expect("songlist list");
    let first = &page.list[0];
    println!("first: {first:?}");
    println!("cover 600: {}", lx_tx::resize_pic(&first.img, 600));

    let tag = &tags.tags[1].list[0];
    let tagged = lx_tx::songlist_list(&sorts[1].id, &tag.id, 2).await.expect("tagged list");
    println!("tag {} page 2 -> {} of {}", tag.name, tagged.list.len(), tagged.total);
    assert!(!tagged.list.is_empty());

    let d = lx_tx::songlist_detail(&first.id, 1).await.expect("detail");
    println!("detail {}: {} songs, info={:?}", first.id, d.list.len(), d.info);
    for m in d.list.iter().take(3) {
        println!("  {}", show(m));
    }
    assert!(!d.list.is_empty());

    let link = format!("https://y.qq.com/n/ryqq/playlist/{}", first.id);
    let d2 = lx_tx::songlist_detail(&link, 1).await.expect("detail by link");
    assert_eq!(d2.info.name, d.info.name);
}

#[tokio::test]
async fn english_lyric_entities() {
    let r = lx_tx::search("Someone Like You Adele", 1, 10).await.expect("search");
    let m = r.list.iter().find(|m| m.name.contains("Someone Like You")).expect("song in results");
    let l = lx_tx::lyric(m).await.expect("lyric");
    let sample: Vec<_> = l.lyric.lines().filter(|x| x.contains('\'')).take(3).collect();
    println!("{} apostrophe lines: {sample:?}", m.name);
    assert!(timed_lines(&l.lyric) >= 10);
    assert!(!l.lyric.contains("&apos;") && !l.lyric.contains("&quot;"));
    assert!(l.tlyric.as_deref().is_none_or(|t| !t.contains("]//")));
}
