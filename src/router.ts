import { createRouter, createWebHashHistory } from 'vue-router'

export const router = createRouter({
  history: createWebHashHistory(),
  routes: [
    { path: '/', component: () => import('./views/Home.vue') },
    { path: '/search', component: () => import('./views/Search.vue') },
    { path: '/browse', component: () => import('./views/Category.vue') },
    { path: '/charts', component: () => import('./views/Category.vue') },
    { path: '/downloads', component: () => import('./views/Downloads.vue') },
    { path: '/chart/:source/:bangid', component: () => import('./views/Detail.vue'), props: r => ({ kind: 'chart', ...r.params }) },
    { path: '/playlist/:source/:id', component: () => import('./views/Detail.vue'), props: r => ({ kind: 'playlist', ...r.params }) },
    { path: '/library/liked', component: () => import('./views/Detail.vue'), props: { kind: 'liked' } },
    { path: '/library/recent', component: () => import('./views/Detail.vue'), props: { kind: 'recent' } },
    { path: '/library/local', component: () => import('./views/Local.vue') },
    { path: '/library/list/:id', component: () => import('./views/Detail.vue'), props: r => ({ kind: 'list', ...r.params }) },
    { path: '/settings', component: () => import('./views/Settings.vue') },
    { path: '/lyrics-float', component: () => import('./views/LyricsFloat.vue') },
    { path: '/:p(.*)*', redirect: '/' },
  ],
})
