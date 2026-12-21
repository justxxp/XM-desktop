import { createRouter, createWebHashHistory } from 'vue-router'

export const router = createRouter({
  history: createWebHashHistory(),
  routes: [
    // 主页与「分类」合并：主页就是原来分类页的内容（歌单/排行榜两个 tab），
    // 不再单独有 Home 那一屏 hero + 热门歌单架（与分类重复）。
    { path: '/', component: () => import('./views/Category.vue') },
    { path: '/search', component: () => import('./views/Search.vue') },
    // 老链接仍可进（同一组件，tab 由路径决定）
    { path: '/browse', redirect: '/' },
    { path: '/charts', component: () => import('./views/Category.vue') },
    { path: '/downloads', component: () => import('./views/Downloads.vue') },
    { path: '/chart/:source/:bangid', component: () => import('./views/Detail.vue'), props: r => ({ kind: 'chart', ...r.params }) },
    { path: '/playlist/:source/:id', component: () => import('./views/Detail.vue'), props: r => ({ kind: 'playlist', ...r.params }) },
    // 搜索页的艺人与专辑卡片走真实 id 进详情（与 CY 的 /discover/{artists|albums}/:source/:id 一致）
    { path: '/artist/:source/:id', component: () => import('./views/Detail.vue'), props: r => ({ kind: 'artist', ...r.params, name: String(r.query.name ?? '') }) },
    { path: '/album/:source/:id', component: () => import('./views/Detail.vue'), props: r => ({ kind: 'album', ...r.params, name: String(r.query.name ?? '') }) },
    { path: '/library/liked', component: () => import('./views/Detail.vue'), props: { kind: 'liked' } },
    { path: '/library/recent', component: () => import('./views/Detail.vue'), props: { kind: 'recent' } },
    { path: '/library/local', component: () => import('./views/Local.vue') },
    { path: '/library/list/:id', component: () => import('./views/Detail.vue'), props: r => ({ kind: 'list', ...r.params }) },
    { path: '/settings', component: () => import('./views/Settings.vue') },
    { path: '/lyrics-float', component: () => import('./views/LyricsFloat.vue') },
    { path: '/:p(.*)*', redirect: '/' },
  ],
})
