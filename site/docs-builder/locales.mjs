import fs from 'node:fs/promises';
import path from 'node:path';

// Intentionally unpaired guides (for example an agent-only guide written in
// English) are reached from another locale through an explicit navigation
// link instead of a translated page.
function validateCrossLinks(sections, localeItems) {
  const crossLocaleLinks = new Map();
  for (const section of sections) {
    for (const group of section.groups) {
      for (const link of group.links) {
        if (
          typeof link.title !== 'string' ||
          !link.title.trim() ||
          typeof link.slug !== 'string' ||
          !link.slug.trim()
        ) {
          throw new Error(
            `Locale "${section.locale.name}" has an invalid cross-locale navigation link`
          );
        }
        const targetName = link.locale || 'en';
        if (targetName === section.locale.name) {
          throw new Error(
            `Locale "${section.locale.name}" cross-locale link "${link.slug}" targets itself; use a guide file`
          );
        }
        const targetItems = localeItems.get(targetName);
        if (!targetItems) {
          throw new Error(
            `Locale "${section.locale.name}" cross-locale link targets unknown locale "${targetName}"`
          );
        }
        const target = targetItems.find((item) => item.slug === link.slug);
        if (!target) {
          throw new Error(
            `Locale "${section.locale.name}" cross-locale link targets missing guide "${link.slug}" in "${targetName}"`
          );
        }
        if (!crossLocaleLinks.has(section.locale.name)) {
          crossLocaleLinks.set(section.locale.name, new Set());
        }
        crossLocaleLinks.get(section.locale.name).add(link.slug);
      }
    }
  }
  return crossLocaleLinks;
}

// Every locale must publish the same paired guide slugs. Declared unpaired
// guides are exempt from the mirror check but must be reachable by navigation.
function validatePairs(primaryName, localeItems, unpairedSlugs, crossLocaleLinks) {
  const primarySlugs = new Set(localeItems.get(primaryName).map((item) => item.slug));
  if (!primarySlugs.has('index')) {
    throw new Error(`Locale "${primaryName}" has no index page; set an indexFile that exists`);
  }
  for (const slug of unpairedSlugs) {
    if (!primarySlugs.has(slug)) {
      throw new Error(`Unpaired guide "${slug}" is not published by "${primaryName}"`);
    }
  }
  const pairedSlugs = new Set([...primarySlugs].filter((slug) => !unpairedSlugs.has(slug)));
  for (const [name, items] of localeItems) {
    if (name === primaryName) continue;
    const slugs = new Set(items.map((item) => item.slug));
    const missing = [...pairedSlugs].filter((slug) => !slugs.has(slug));
    const extra = [...slugs].filter((slug) => !pairedSlugs.has(slug));
    if (missing.length > 0 || extra.length > 0) {
      const parts = [];
      if (missing.length > 0) parts.push(`missing ${missing.join(', ')}`);
      if (extra.length > 0) parts.push(`unexpected ${extra.join(', ')}`);
      throw new Error(
        `Locale "${name}" must mirror every paired guide slug of "${primaryName}": ${parts.join('; ')}`
      );
    }
    if (!slugs.has('index')) {
      throw new Error(`Locale "${name}" has no index page; set an indexFile that exists`);
    }
    for (const slug of unpairedSlugs) {
      if (!crossLocaleLinks.get(name)?.has(slug)) {
        throw new Error(
          `Locale "${name}" navigation must link to the unpaired "${slug}" guide`
        );
      }
    }
  }
}

// Navigation groups must describe the same paired guide membership in every
// locale, even though their titles are localized. Unpaired guides are reached
// through cross-locale links and do not participate in this mirror check.
function validateGroups(primaryName, sections, localeItems) {
  const groupSignature = (name) =>
    sections
      .filter((section) => section.locale.name === name)
      .flatMap((section) =>
        section.groups.map((group) =>
          group.items
            .filter((item) => !item.unpaired)
            .map((item) => item.slug)
            .sort()
            .join(',')
        )
      );
  const referenceSignature = groupSignature(primaryName);
  for (const name of localeItems.keys()) {
    const signature = groupSignature(name);
    if (
      signature.length !== referenceSignature.length ||
      signature.some((value, index) => value !== referenceSignature[index])
    ) {
      throw new Error(
        `Locale "${name}" navigation groups must mirror "${primaryName}"`
      );
    }
  }
}

// Technical Reference entries are navigation-only links to authoritative
// sources. Validate that they exist and that every locale lists the same set.
async function validateReferences(repoRoot, localeInfos) {
  const referencePaths = new Map();
  for (const info of localeInfos.values()) {
    const reference = info.reference;
    if (!reference) continue;
    if (
      typeof reference.title !== 'string' ||
      !reference.title.trim() ||
      !Array.isArray(reference.links)
    ) {
      throw new Error(`Locale "${info.name}" has an invalid Technical Reference block`);
    }
    const paths = [];
    for (const link of reference.links) {
      if (
        typeof link.title !== 'string' ||
        !link.title.trim() ||
        typeof link.path !== 'string' ||
        !link.path.trim()
      ) {
        throw new Error(`Locale "${info.name}" has an invalid Technical Reference link`);
      }
      try {
        await fs.stat(path.join(repoRoot, link.path));
      } catch {
        throw new Error(
          `Locale "${info.name}" Technical Reference points at a missing source: ${link.path}`
        );
      }
      paths.push(link.path);
    }
    referencePaths.set(info.name, paths.sort());
  }
  if (referencePaths.size > 1) {
    const [referenceName, referenceList] = referencePaths.entries().next().value;
    for (const [name, paths] of referencePaths) {
      if (paths.join('\n') !== referenceList.join('\n')) {
        throw new Error(
          `Locale "${name}" Technical Reference must list the same sources as "${referenceName}"`
        );
      }
    }
  }
}

export async function validateLocales(repoRoot, { sections, allItems, localeInfos, localeItems }) {
  const crossLocaleLinks = validateCrossLinks(sections, localeItems);
  if (localeItems.size > 1) {
    const primaryName = localeItems.keys().next().value;
    const unpairedSlugs = new Set(allItems.filter(item => item.unpaired).map(item => item.slug));
    validatePairs(primaryName, localeItems, unpairedSlugs, crossLocaleLinks);
    validateGroups(primaryName, sections, localeItems);
  }
  await validateReferences(repoRoot, localeInfos);
}
