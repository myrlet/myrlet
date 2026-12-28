import { ArrowDownToLine, ArrowUpToLine, ArrowLeft, BarChart2, ChevronsDownUp, ChevronsUpDown, Search, X } from "lucide-react";
import type { ActivityFilter } from "../../../model/activityFilters";
import { IconButton } from "../../../shared/ui/Button";
import { ToolDurations } from "../ToolDurations";
import { ACTIVITY_FILTERS } from "../activityFacts";
import type { useActivityTimeline } from "./useActivityTimeline";

export function ActivityToolbar({
  matches, filter, selectFilter, loaded, returnToErrors, locateInStream,
  viewMode, setViewMode, followingLatest, jumpToLatest, jumpToTop, canExpand, collapse, toggleAll,
  searchOpen, openSearch, closeSearch, searchTriggerRef, searchField,
  query, trimmedQuery, beforeFilter, setQuery, setLocated, setContinueSearch,
}: ReturnType<typeof useActivityTimeline>["toolbar"]) {
  const shownItems = matches[filter];
  const bulkLabel = collapse ? "Collapse all" : "Expand all";
  return (
    <>
      <div className="log-controls">
        <div className="log-controls-left">
          {matches.errors.length > 0 && (
            <button
              type="button"
              className="activity-error-pill tabular"
              aria-pressed={filter === "errors"}
              onClick={() => selectFilter(filter === "errors" ? "all" : "errors")}
            >
              {matches.errors.length} {matches.errors.length === 1 ? "error" : "errors"}
            </button>
          )}
          {loaded !== null && <span className="activity-scope text-muted tabular">{loaded} loaded</span>}
          {returnToErrors && (
            <button type="button" className="bench-copy" onClick={returnToErrors}>
              <ArrowLeft size={14} aria-hidden />Back to errors
            </button>
          )}
        </div>
        <div className="activity-toolbar-utilities">
          <select
            className="activity-filter-select tabular"
            aria-label="Filter Activity"
            value={filter}
            onChange={(event) => selectFilter(event.target.value as ActivityFilter)}
          >
            {ACTIVITY_FILTERS.map((entry) => (
              <option key={entry.id} value={entry.id}>
                {`${entry.label} (${matches[entry.id].length})`}
              </option>
            ))}
          </select>
          <ToolDurations items={matches.tools} onLocate={locateInStream} />
          {shownItems.length > 1 && (
            <button
              type="button"
              className="bench-copy"
              aria-pressed={viewMode === "waterfall"}
              title={viewMode === "waterfall" ? "Switch to Stream view" : "Switch to Waterfall timeline view"}
              onClick={() => setViewMode((m) => (m === "waterfall" ? "stream" : "waterfall"))}
            >
              <BarChart2 size={13} aria-hidden />
              <span>{viewMode === "waterfall" ? "Stream" : "Waterfall"}</span>
            </button>
          )}
          {!searchOpen && (
            <button
              ref={searchTriggerRef}
              className="bench-copy"
              aria-label="Search Activity"
              title="Search Activity"
              onClick={openSearch}
            >
              <Search size={13} />
              <span>Search</span>
            </button>
          )}
          {viewMode === "stream" && shownItems.length > 0 && (
            <>
              <IconButton title="Top" label="Top" onClick={jumpToTop}>
                <ArrowUpToLine size={14} />
              </IconButton>
              <IconButton title={followingLatest ? "Following latest" : "Jump to latest"}
                data-following={followingLatest || undefined} label="Bottom" onClick={jumpToLatest}>
                <ArrowDownToLine size={14} />
              </IconButton>
            </>
          )}
          {viewMode === "stream" && canExpand && (
            <IconButton className="activity-expand-action"
              label={bulkLabel} title={bulkLabel} onClick={toggleAll}>
              {collapse ? <ChevronsDownUp size={15} aria-hidden /> : <ChevronsUpDown size={15} aria-hidden />}
            </IconButton>
          )}
        </div>
      </div>
      {searchOpen ? (
        <div
          className="activity-search activity-search-full"
          onKeyDown={(event) => {
            if (event.key !== "Escape" || event.nativeEvent.isComposing) return;
            event.preventDefault();
            event.stopPropagation();
            if (query !== "") {
              beforeFilter();
              setQuery("");
              setContinueSearch(false);
              searchField.current?.focus({ preventScroll: true });
            } else {
              closeSearch();
            }
          }}
        >
          <Search size={13} strokeWidth={1.75} aria-hidden="true" />
          <input
            ref={searchField}
            type="search"
            className="activity-search-input"
            placeholder="Search Activity…"
            aria-label="Search Activity"
            value={query}
            onChange={(event) => {
              beforeFilter();
              setLocated(null);
              setQuery(event.target.value);
              setContinueSearch(false);
            }}
          />
          {trimmedQuery && filter !== "all" ? (
            <button
              type="button"
              className="bench-copy"
              aria-label="Reset Activity search and filter"
              onClick={() => {
                selectFilter("all");
                setQuery("");
                setContinueSearch(false);
                searchField.current?.focus();
              }}
            >
              Reset
            </button>
          ) : null}
          <button
            type="button"
            className="activity-search-close"
            aria-label="Close search"
            title="Close search"
            onClick={closeSearch}
          >
            <X size={12} strokeWidth={1.75} aria-hidden="true" />
          </button>
        </div>
      ) : null}
    </>
  );
}
