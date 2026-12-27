import { createElement } from 'react';
import { cleanup, render, screen } from '@testing-library/react';
import { afterEach, expect, it } from 'vitest';
import type { ProgressStep } from '../../api/types';
import { PlanSection } from './ExecutionPlan';
import { hasStepEstimate, reportedStepDurationMs, stepPace, stepReport } from './planSegments';

afterEach(cleanup);
const panel = (steps: ProgressStep[]) => createElement(PlanSection, { status: 'running', steps });
const weights = (meter: HTMLElement) => Array.from(meter.children, el => Number((el as HTMLElement).style.flexGrow));
const step = (estimateMin: number, i: number): ProgressStep => ({index:i+1, title:`Step ${i+1}`, status:'pending', estimateMin});

it('allocates the entire rail to seven completed one-minute steps without timestamps', () => {
  const steps = Array.from({length:7}, (_,i) => ({...step(1,i),status:'done' as const}));
  render(createElement(PlanSection,{status:'finished',steps}));
  const meter = screen.getByRole('progressbar');
  expect(weights(meter)).toEqual(Array(7).fill(1));
  expect(meter.getAttribute('aria-valuenow')).toBe('7');
  expect(Array.from(meter.children, el => el.getAttribute('data-status'))).toEqual(Array(7).fill('done'));
  expect(screen.queryByText(/estimates incomplete/i)).toBeNull();
});

it('uses estimates from pending onward and changes width only when the estimate is revised', () => {
  const steps = [2,6,2].map(step);
  const view = render(panel(steps));
  const meter = screen.getByRole('progressbar');
  expect(weights(meter)).toEqual([2,6,2]);
  view.rerender(panel(steps.map(s => ({...s,status:'done',startedAtMs:0,endedAtMs:480000}))));
  expect(weights(meter)).toEqual([2,6,2]);
  view.rerender(panel([{...steps[0],estimateMin:5}, ...steps.slice(1)]));
  expect(weights(meter)).toEqual([5,6,2]);
});

it('uses a labeled count-based rail when estimate data is incomplete', () => {
  render(panel([step(0,0), step(6,1)]));
  const meter = screen.getByRole('progressbar');
  expect(weights(meter)).toEqual([1,1]);
  expect(meter.getAttribute('aria-valuetext')).toContain('Step estimates incomplete; sized by step count');
});

it('keeps an absent, non-finite or reversed step interval distinct from zero', () => {
  expect(reportedStepDurationMs({ startedAtMs: 0, endedAtMs: 0 })).toBe(0);
  expect(reportedStepDurationMs({ startedAtMs: 0, endedAtMs: 5 })).toBe(5);
  expect(reportedStepDurationMs({ endedAtMs: 1 })).toBeNull();
  for (const endedAtMs of [null, NaN, Infinity, 9]) {
    expect(reportedStepDurationMs({ startedAtMs: 10, endedAtMs })).toBeNull();
  }
});

it('measures overrun in whole minutes and ignores unsafe or fractional estimates', () => {
  const running = { ...step(1, 0), status: 'running' as const, startedAtMs: 0 };
  expect(stepPace(running, 119_999)).toEqual({ elapsedMin: 1, isOverrun: false });
  expect(stepPace(running, 120_000)).toEqual({ elapsedMin: 2, isOverrun: true });
  expect(stepPace({ ...running, endedAtMs: 0 }, 120_000)).toEqual({ elapsedMin: 0, isOverrun: false });
  for (const estimateMin of [0, -1, 1.5, NaN, Infinity, Number.MAX_SAFE_INTEGER + 1]) {
    expect(hasStepEstimate({ estimateMin })).toBe(false);
    expect(stepPace({ ...running, estimateMin }, 120_000).isOverrun).toBe(false);
  }
});

it('orders a copy of the report and distinguishes skipped steps from done steps', () => {
  const done = { ...step(2, 1), status: 'done' as const };
  const skipped = { ...step(1, 0), status: 'skipped' as const };
  const report = stepReport(Object.freeze([done, skipped]), 'running', false);
  expect(report).toEqual({
    steps: [skipped, done], historical: true, done: 1, skipped: 1, knownSteps: 2, completedSteps: 2,
  });
  expect(stepReport(null, 'running', true)).toMatchObject({ steps: [], historical: false, knownSteps: 0 });
});
