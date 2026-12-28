import fs from 'node:fs/promises';
import path from 'node:path';

export async function readConfig(siteDir) {
  const config = JSON.parse(await fs.readFile(path.join(siteDir, 'docs-config.json'), 'utf8'));
  const siteOrigin = typeof config.siteOrigin === 'string' ? config.siteOrigin.replace(/\/+$/, '') : '';
  return { ...config, siteOrigin };
}

/*
 * Locale configuration is explicit. Each section names one locale, and the
 * recursive English section excludes the `zh` directory so the two languages
 * never blend into a single sidebar or search index.
 */
const CHROME = {
  en: {
    ogLocale: 'en_US',
    socialAlt: 'Myrlet — Many as one. Let your agents work together across your machines.',
    langSwitchLabel: 'Language',
    searchAria: 'Search documentation',
    searchPlaceholder: 'Search the guides…',
    searchHint: 'Use ↑ ↓ to move, Enter to open, Esc to close.',
    searchResults: 'Search results',
    navAria: 'Documentation navigation',
    guides: 'All guides',
    onThisPage: 'On this page',
    singleSection: 'Single-section guide',
    pagerAria: 'Pagination',
    previous: 'Previous',
    next: 'Next',
    copyMarkdown: 'Copy Markdown',
    copied: 'Copied',
    copyFailed: 'Copy failed',
    copy: 'Copy',
    source: 'Source',
    skip: 'Skip to content',
    close: 'Close search',
    brandHome: 'Myrlet home',
    colorTheme: 'Color theme',
    themeSystem: 'Follow the system color theme',
    themeLight: 'Use the light color theme',
    themeDark: 'Use the dark color theme',
    themeSystemTitle: 'System',
    themeLightTitle: 'Light',
    themeDarkTitle: 'Dark',
    searchLoading: 'Loading index…',
    searchUnavailable: 'Search is unavailable. Reopen search to retry.',
    searchEmpty: 'Type to search the guides and their commands.',
    searchNoMatches: 'No matches for “{query}”.',
  },
  zh: {
    ogLocale: 'zh_CN',
    socialAlt: 'Myrlet — 让你的智能体跨机器协同工作。',
    langSwitchLabel: '语言',
    searchAria: '搜索文档',
    searchPlaceholder: '搜索指南…',
    searchHint: '使用 ↑ ↓ 移动，Enter 打开，Esc 关闭。',
    searchResults: '搜索结果',
    navAria: '文档导航',
    guides: '全部指南',
    onThisPage: '本页内容',
    singleSection: '单节指南',
    pagerAria: '分页',
    previous: '上一篇',
    next: '下一篇',
    copyMarkdown: '复制 Markdown',
    copied: '已复制',
    copyFailed: '复制失败',
    copy: '复制',
    source: '源码',
    skip: '跳至正文',
    close: '关闭搜索',
    brandHome: 'Myrlet 首页',
    colorTheme: '配色主题',
    themeSystem: '跟随系统配色主题',
    themeLight: '使用浅色主题',
    themeDark: '使用深色主题',
    themeSystemTitle: '跟随系统',
    themeLightTitle: '浅色',
    themeDarkTitle: '深色',
    searchLoading: '正在加载索引…',
    searchUnavailable: '搜索暂不可用。重新打开搜索以重试。',
    searchEmpty: '输入关键字以搜索指南及其中的命令。',
    searchNoMatches: '未找到“{query}”的匹配项。',
  },
};

export function localeInfo(name, locales) {
  const raw = locales?.[name] || {};
  const normalized = name === 'en' ? '' : name;
  return {
    name,
    htmlLang: raw.htmlLang || (name === 'zh' ? 'zh-CN' : name),
    output:
      typeof raw.output === 'string'
        ? raw.output.replace(/^\/+|\/+$/g, '')
        : normalized,
    languageName: raw.languageName || (name === 'zh' ? '简体中文' : 'English'),
    docsLabel: raw.docsLabel || (name === 'zh' ? '文档' : 'Docs'),
    titleSuffix: raw.titleSuffix || (name === 'zh' ? 'Myrlet 文档' : 'Myrlet Docs'),
    reference: raw.reference || null,
    chrome: CHROME[name] || CHROME.en,
  };
}
