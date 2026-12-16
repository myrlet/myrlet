import { cleanup, fireEvent, render, screen, within } from '@testing-library/react';
import {afterEach, expect, it} from 'vitest';
import {makeTaskRecord} from '../../test/fixtures';
import {PlanSection} from './ExecutionPlan';
import {ResultAndArtifacts} from './ResultAndArtifacts';
import {TaskRelatedResources} from './TaskRelatedResources';
import {isRelated, taskDeliverables} from '../../model/taskDeliverables';
import type {ProgressStep} from '../../api/types';

afterEach(cleanup);
it('keeps registered links separate from Markdown and Task references',async ()=>{
  const task=makeTaskRecord('artifacts',{deliverable:{result:{markdown:'See [Unregistered](https://github.com/acme/demo/pull/99).',sha256:'a'.repeat(64),recordedAtMs:1},artifacts:[],links:[{id:'lnk_1',title:'Patch',url:'https://github.com/acme/demo/pull/42'},{id:'lnk_2',title:'Guide',url:'https://example.com/guide.pdf'}]},task:{...makeTaskRecord('t').task,externalReferences:['https://github.com/acme/demo/issues/2']}});
  const all=taskDeliverables(task);
  render(<><ResultAndArtifacts task={task}/><TaskRelatedResources related={all.filter(isRelated)}/></>);
  const outputs=screen.getByRole('list',{name:'Deliverable links'});
  expect(within(outputs).getByRole('link',{name:/acme\/demo #42 · Open PR/})).toBeTruthy();
  expect(within(outputs).getByRole('link',{name:'Guide'}).getAttribute('href')).toBe('https://example.com/guide.pdf');
  expect(await screen.findByRole('link',{name:/Unregistered/})).toBeTruthy();
  expect(within(outputs).getAllByRole('link')).toHaveLength(2);
  const related=screen.getByRole('list',{name:'Related resources list'});
  expect(within(related).getAllByRole('link')).toHaveLength(1);
});
it('shows notes inline and updates them without opening another disclosure',()=>{
  const steps:ProgressStep[]=[{index:1,title:'Check',estimateMin:2,status:'pending',detail:'Run regression checks.'}];
  const view=render(<PlanSection steps={steps} status="running"/>);
  const active=[{...steps[0],status:'running' as const}];
  view.rerender(<PlanSection steps={active} status="running"/>);
  expect(screen.getByText('Run regression checks.').closest('details')?.open).toBe(true);
  expect(view.container.querySelector('.overview-plan-step details')).toBeNull();
  view.rerender(<PlanSection steps={[{...active[0],detail:'An updated note.'}]} status="running"/>);
  expect(screen.getByText('An updated note.')).toBeTruthy();
  view.rerender(<PlanSection steps={active} status="finished" live={false}/>);
  expect(view.container.querySelector('[aria-current="step"]')).toBeNull();
  expect(view.container.querySelector<HTMLDetailsElement>('.overview-plan-disclosure')?.open).toBe(true);
});

it('keeps state, estimated width and resolution count independent for every ordered pair', () => {
  const statuses = ['pending','running','blocked','done','skipped'] as const;
  const view = render(<PlanSection steps={[]} status="running"/>);
  for (const first of statuses) for (const second of statuses) {
    const pair = [first, second];
    const steps = pair.map((status, i) => ({ index: i+1, title: `Step ${i+1}`, status,
      estimateMin: i+1 }));
    view.rerender(<PlanSection steps={steps} status="running"/>);
    const meter = screen.getByRole('progressbar');
    const segments = Array.from(meter.children) as HTMLElement[];
    expect(segments.map(el => el.dataset.status)).toEqual(pair);
    expect(segments.map(el => el.style.flexGrow)).toEqual(['1', '2']);
    const done = pair.filter(s => s === 'done').length;
    const skipped = pair.filter(s => s === 'skipped').length;
    expect(meter.getAttribute('aria-valuenow')).toBe(String(done+skipped));
    const expectedCount = `${done}/2 completed${skipped > 0 ? ` · ${skipped} skipped` : ''}`;
    expect(screen.getByLabelText('Reported step counts').textContent).toContain(expectedCount);
    expect(view.container.querySelectorAll('[data-current]')).toHaveLength(pair.filter(s => s==='running'||s==='blocked').length);
  }
});

it('locates every parallel or blocked step and keeps historical observations static', () => {
  const statuses:ProgressStep['status'][]=['done','running','pending','skipped','blocked','done','running','pending','blocked'];
  const steps=statuses.map((status,i)=>({index:i+1,status,estimateMin:i+1,title:`Work ${i+1}`}));
  const view=render(<PlanSection steps={steps} status="running"/>);
  const picker=view.container.querySelector<HTMLDetailsElement>('.plan-step-picker')!;
  for (const index of [2,5,7,9]) {
    fireEvent.click(picker.querySelector('summary')!);
    const row=view.container.querySelector<HTMLElement>(`[data-step-index="${index}"]`)!;
    row.scrollIntoView=vi.fn();
    fireEvent.click(within(picker).getByRole('button',{name:new RegExp(`Work ${index}$`)}));
    expect(document.activeElement).toBe(row);
    expect(picker.open).toBe(false);
  }
  for(const status of ['running','finished','cancelled'] as const) {
    view.rerender(<PlanSection steps={steps} status={status} live={false}/>);
    expect(view.container.querySelector('.plan-step-picker')).toBeNull();
    expect(view.container.querySelector('[data-current]')).toBeNull();
    expect(Array.from(view.container.querySelectorAll('.overview-plan-step'),e=>e.getAttribute('data-status'))).toEqual(statuses);
  }
});
