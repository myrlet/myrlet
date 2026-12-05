import { createElement } from 'react';
import { cleanup, render, screen } from '@testing-library/react';
import { afterEach, expect, it } from 'vitest';
import type { ProgressStep } from '../../api/types';
import { PlanSection } from './ExecutionPlan';

afterEach(cleanup);
const panel = (steps: ProgressStep[]) => createElement(PlanSection, { status: 'dispatched', steps });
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
