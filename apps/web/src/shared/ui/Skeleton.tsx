/**
 * Structured loading skeletons that match real row anatomy (avatar + text lines)
 * with fixed dimensions so resolving async reads never causes layout shift.
 */

export function SettingsListSkeleton({ label, rows = 3 }: { readonly label: string; readonly rows?: number }) {
  return (
    <div className="settings-rows" role="status" aria-busy="true" aria-label={label}>
      <span className="visually-hidden">{label}</span>
      {Array.from({ length: rows }, (_, index) => (
        <div className="skeleton-settings-row" key={index} aria-hidden="true">
          <div className="skeleton-row-lines">
            <span className="skeleton-line" data-width={index % 2 === 0 ? "35%" : "45%"} />
            <span className="skeleton-line" data-width={index % 2 === 0 ? "60%" : "50%"} />
          </div>
          <span className="skeleton-pill" />
        </div>
      ))}
    </div>
  );
}

export function InboxListSkeleton({ label = "Loading messages…" }: { readonly label?: string }) {
  return (
    <div className="skeleton-inbox-list" role="status" aria-busy="true" aria-label={label}>
      <span className="visually-hidden">{label}</span>
      {[0, 1, 2, 3].map((index) => (
        <div className="skeleton-inbox-row" key={index} aria-hidden="true">
          <div className="skeleton-inbox-byline">
            <span className="skeleton-avatar" />
            <span className="skeleton-line" data-width={index % 2 === 0 ? "30%" : "40%"} />
            <span className="skeleton-line skeleton-line-right" data-width="18%" />
          </div>
          <span className="skeleton-line" data-width={index % 2 === 0 ? "82%" : "68%"} />
        </div>
      ))}
    </div>
  );
}

export function WebhookListSkeleton({ label = "Loading deliveries…" }: { readonly label?: string }) {
  return (
    <div className="skeleton-webhook-list" role="status" aria-busy="true" aria-label={label}>
      <span className="visually-hidden">{label}</span>
      {[0, 1, 2].map((index) => (
        <div className="skeleton-webhook-row" key={index} aria-hidden="true">
          <div className="skeleton-inbox-byline">
            <span className="skeleton-line" data-width="24%" />
            <span className="skeleton-line" data-width="36%" />
          </div>
          <span className="skeleton-line" data-width="58%" />
        </div>
      ))}
    </div>
  );
}
