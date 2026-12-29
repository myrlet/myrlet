const labels = {
  "ready-for-review": "Ready for Review",
  "review-requested": "Review Requested",
  "changes-requested": "Changes Requested",
  approved: "Approved",
  merged: "Merged",
  blocked: "Blocked",
};

/** Only consume the routing prefix. Quoted statuses, code and prose stay Markdown. */
export function chatHeader(markdown: string) {
  const tag = /^ {0,3}((?:@[\w:-]+[ ,\t]+)*)\[([a-z-]+)\](?!\()/i.exec(markdown);
  const status = tag?.[2].toLowerCase();
  if (!tag || !status || !Object.hasOwn(labels, status)) return { body: markdown };
  let rest = markdown.slice(tag[0].length).trimStart();
  const pr = /^(?:PR\s+)?(?:(https:\/\/github\.com\/[\w.-]+\/[\w.-]+\/pull\/(\d+))|#(\d+))(?=\s|$)/i.exec(rest);
  if (pr) rest = rest.slice(pr[0].length).trimStart();
  const head = /^(?:head|commit)\s*[:=]?\s*(`?)([a-f0-9]{40})\1(?=\s|$|[,;:])/i.exec(rest);
  if (head) rest = rest.slice(head[0].length).trimStart();
  return {
    status, label: labels[status as keyof typeof labels], pr: pr?.[2] ?? pr?.[3], href: pr?.[1], sha: head?.[2],
    body: [tag[1].trim(), rest].filter(Boolean).join(" "),
  };
}
