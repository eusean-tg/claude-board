import { describe, expect, it } from 'vitest';
import {
  applyRunOverlay,
  canvasToGraph,
  graphToCanvas,
  layoutGraph,
  validateGraph,
} from '../flowGraph';

const graph = {
  nodes: [
    { id: 'build', kind: 'work', agentId: 1, title: 'Build', position: { x: 12, y: 24 } },
    { id: 'review', kind: 'review', agentId: 2, title: 'Review', position: { x: 330, y: 24 } },
  ],
  edges: [{ from: 'build', to: 'review', condition: 'on_success' }],
  viewport: { x: 2, y: 3, zoom: 0.8 },
};

describe('flowGraph', () => {
  it('round-trips nodes, edge conditions, and viewport', () => {
    const canvas = graphToCanvas(graph);
    expect(canvas.edges[0].data.condition).toBe('on_success');
    expect(canvasToGraph(canvas.nodes, canvas.edges, graph.viewport)).toEqual(graph);
  });

  it('lays waves left to right deterministically', () => {
    const laidOut = layoutGraph({ ...graph, nodes: graph.nodes.map((node) => ({ ...node, position: {} })) });
    expect(laidOut.nodes.find((node) => node.id === 'build').position).toEqual({ x: 60, y: 80 });
    expect(laidOut.nodes.find((node) => node.id === 'review').position.x).toBeGreaterThan(60);
  });

  it('reports duplicate, dangling, cycle, and multiple success sinks', () => {
    expect(validateGraph({ nodes: [graph.nodes[0], graph.nodes[0]], edges: [] }).errors.join(' ')).toMatch(/duplicate/i);
    expect(validateGraph({ nodes: graph.nodes, edges: [{ from: 'missing', to: 'review', condition: 'always' }] }).errors.join(' ')).toMatch(/dangling/i);
    expect(validateGraph({ nodes: graph.nodes, edges: [...graph.edges, { from: 'review', to: 'build', condition: 'always' }] }).errors.join(' ')).toMatch(/cycle/i);
    expect(validateGraph({ nodes: [...graph.nodes, { ...graph.nodes[1], id: 'ship' }], edges: [] }).errors.join(' ')).toMatch(/deliverable/i);
  });

  it('maps run node task statuses without changing the saved graph', () => {
    const canvas = graphToCanvas(graph);
    const overlaid = applyRunOverlay(canvas.nodes, [
      { nodeId: 'build', taskId: 91, status: 'in_progress', isRunning: true },
    ]);
    expect(overlaid[0].data.run).toEqual({ taskId: 91, status: 'in_progress', isRunning: true });
    expect(canvas.nodes[0].data.run).toBeUndefined();
  });
});
