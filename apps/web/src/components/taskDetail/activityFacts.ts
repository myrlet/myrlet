/**
 * Shared Activity facts: public entry point re-exporting the classification,
 * reasoning, preview, time and download helpers from cohesive submodules.
 *
 * Pure helpers only. Activity is never a verdict: a missing field stays unknown, an `isError`
 * report stays on its call, and nothing is inferred from the Task's final status.
 */

export * from "./activityFacts/classification";
export * from "./activityFacts/download";
export * from "./activityFacts/presentation";
export * from "./activityFacts/reasoning";
export * from "./activityFacts/text";
export * from "./activityFacts/time";

export { formatDurationMs as formatDuration } from "../../format";
