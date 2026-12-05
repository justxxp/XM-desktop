use lx_core::MusicInfo;
use lx_userapi::{parse_script_info, UserApiRuntime};
use std::time::Duration;

const SCRIPT: &str = r#"/**
 * @name 测试源
 * @description sandbox self-test
 * @version 1.0.0
 * @author lx-am
 */
const { EVENT_NAMES, request, on, send, utils, currentScriptInfo } = globalThis.lx
const qualitys = ['128k', '320k', 'flac', 'flac24bit', 'hires']
const httpGet = url => new Promise((resolve, reject) => {
  request(url, { method: 'get', timeout: 10000 }, (err, resp) => err ? reject(err) : resolve(resp))
})
on(EVENT_NAMES.request, async ({ source, action, info }) => {
  if (action !== 'musicUrl') throw new Error('action not supported')
  await new Promise(r => setTimeout(r, 20))
  const resp = await httpGet('http://search.kuwo.cn/r.s?client=kt&all=test&pn=0&rn=1&ft=music&encoding=utf8&rformat=json&vermerge=1&mobi=1')
  const md5 = utils.crypto.md5('abc')
  const enc = utils.crypto.aesEncrypt(utils.buffer.from('hello'), 'aes-128-ecb', 'e82ckenh8dichen8', '').toString('hex')
  const inflated = (await utils.zlib.inflate(await utils.zlib.deflate(Buffer.from('zz')))).toString()
  return `https://example.com/${source}/${info.musicInfo.songmid}.mp3?q=${info.type}&s=${resp.statusCode}&total=${typeof resp.body === 'object'}&md5=${md5}&aes=${enc.length}&z=${inflated}&n=${encodeURIComponent(currentScriptInfo.name)}`
})
send(EVENT_NAMES.inited, {
  openDevTools: false,
  sources: {
    kw: { name: '酷我', type: 'music', actions: ['musicUrl'], qualitys },
    tx: { name: 'QQ', type: 'music', actions: ['musicUrl', 'lyric'], qualitys: ['128k'] },
    xx: { name: 'bad', type: 'music', actions: ['musicUrl'], qualitys },
  },
})
"#;

#[tokio::test(flavor = "multi_thread")]
async fn runs_custom_source() {
    let meta = parse_script_info(SCRIPT).unwrap();
    assert_eq!(meta.name, "测试源");
    assert_eq!(meta.version, "1.0.0");
    let rt = UserApiRuntime::start(SCRIPT.to_string(), meta, tokio::runtime::Handle::current()).await.unwrap();
    assert_eq!(rt.init.sources.len(), 2, "{:?}", rt.init);
    assert_eq!(rt.init.sources["kw"].qualitys, vec!["128k", "320k", "flac", "flac24bit"]);
    assert_eq!(rt.init.sources["tx"].actions, vec!["musicUrl"]);
    let mut info = MusicInfo::online("kw", "12345", "晴天", "周杰伦");
    info.meta.album_name = "叶惠美".into();
    let url = rt.music_url(&info, "320k").await.unwrap();
    println!("{url}");
    assert!(url.starts_with("https://example.com/kw/12345.mp3?q=320k&s=200&total=true&md5=900150983cd24fb0d6963f7d28e17f72&aes=32&z=zz"));
    let err = rt.music_url(&MusicInfo::online("wy", "1", "a", "b"), "128k").await.unwrap_err();
    assert!(err.to_string().contains("不支持"));
    let r = rt.request("kw", "lyric", serde_json::json!({}), Duration::from_secs(5)).await.unwrap_err();
    assert!(r.to_string().contains("action not supported"), "{r}");
}

#[tokio::test(flavor = "multi_thread")]
async fn reports_init_errors() {
    let script = "/**\n * @name bad\n */\nthrow new Error('boom')";
    let err = UserApiRuntime::start(script.into(), parse_script_info(script).unwrap(), tokio::runtime::Handle::current()).await.err().unwrap();
    assert!(err.to_string().contains("boom"), "{err}");
    let script = "/**\n * @name loop\n */\nwhile(true){}";
    let err = UserApiRuntime::start(script.into(), parse_script_info(script).unwrap(), tokio::runtime::Handle::current()).await.err().unwrap();
    println!("{err}");
}
