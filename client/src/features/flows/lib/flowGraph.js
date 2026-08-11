export const EDGE_CONDITIONS = ['on_success', 'on_failure', 'always', 'on_any'];

export function graphToCanvas(graph = {}) {
  return {
    nodes: (Array.isArray(graph.nodes) ? graph.nodes : []).map((node) => ({
      id: node.id,
      type: 'agent',
      position: node.position || { x: 0, y: 0 },
      data: { ...node },
    })),
    edges: (Array.isArray(graph.edges) ? graph.edges : []).map((edge, index) => ({
      id: edge.id || `${edge.from}-${edge.to}-${index}`,
      source: edge.from,
      target: edge.to,
      type: 'condition',
      label: edge.condition || 'on_success',
      data: { condition: edge.condition || 'on_success' },
    })),
    viewport: graph.viewport || { x: 0, y: 0, zoom: 1 },
  };
}

export function canvasToGraph(nodes, edges, viewport) {
  return {
    nodes: nodes.map(({ id, position, data }) => {
      const { run: _run, ...node } = data;
      return { ...node, id, position };
    }),
    edges: edges.map((edge) => ({
      from: edge.source,
      to: edge.target,
      condition: edge.data?.condition || edge.label || 'on_success',
    })),
    viewport: viewport || { x: 0, y: 0, zoom: 1 },
  };
}

export function layoutGraph(graph) {
  const incoming = new Map(graph.nodes.map((node) => [node.id, 0]));
  const children = new Map();
  graph.edges.forEach(({ from, to }) => {
    incoming.set(to, (incoming.get(to) || 0) + 1);
    children.set(from, [...(children.get(from) || []), to]);
  });
  const wave = new Map();
  const queue = [...incoming].filter(([, count]) => count === 0).map(([id]) => id).sort();
  queue.forEach((id) => wave.set(id, 0));
  while (queue.length) {
    const id = queue.shift();
    for (const child of (children.get(id) || []).sort()) {
      wave.set(child, Math.max(wave.get(child) || 0, (wave.get(id) || 0) + 1));
      incoming.set(child, incoming.get(child) - 1);
      if (incoming.get(child) === 0) queue.push(child);
    }
  }
  const rows = new Map();
  return {
    ...graph,
    nodes: graph.nodes.map((node) => {
      const column = wave.get(node.id) || 0;
      const row = rows.get(column) || 0;
      rows.set(column, row + 1);
      return { ...node, position: { x: 60 + column * 310, y: 80 + row * 190 } };
    }),
  };
}

export function validateGraph(graph) {
  const errors = [];
  const ids = new Set();
  for (const node of graph.nodes || []) {
    if (ids.has(node.id)) errors.push(`Duplicate node ID: ${node.id}`);
    ids.add(node.id);
  }
  const adjacency = new Map();
  const incoming = new Map([...ids].map((id) => [id, 0]));
  for (const edge of graph.edges || []) {
    if (!ids.has(edge.from) || !ids.has(edge.to)) {
      errors.push(`Dangling edge: ${edge.from} → ${edge.to}`);
      continue;
    }
    adjacency.set(edge.from, [...(adjacency.get(edge.from) || []), edge.to]);
    incoming.set(edge.to, incoming.get(edge.to) + 1);
  }
  const counts = new Map(incoming);
  const queue = [...counts].filter(([, count]) => count === 0).map(([id]) => id);
  let visited = 0;
  while (queue.length) {
    const id = queue.shift();
    visited += 1;
    for (const child of adjacency.get(id) || []) {
      counts.set(child, counts.get(child) - 1);
      if (counts.get(child) === 0) queue.push(child);
    }
  }
  if (visited !== ids.size) errors.push('Flow contains a cycle.');
  const successChildren = new Map();
  for (const edge of graph.edges || []) {
    if (edge.condition === 'always' || edge.condition === 'on_success') {
      successChildren.set(edge.from, [...(successChildren.get(edge.from) || []), edge.to]);
    }
  }
  const roots = [...incoming].filter(([, count]) => count === 0).map(([id]) => id);
  const reachable = new Set();
  const work = [...roots];
  while (work.length) {
    const id = work.shift();
    if (reachable.has(id)) continue;
    reachable.add(id);
    work.push(...(successChildren.get(id) || []));
  }
  const sinks = [...reachable].filter((id) => !(successChildren.get(id) || []).some((child) => reachable.has(child)));
  if (sinks.length !== 1) errors.push(`Flow needs exactly one deliverable sink; found ${sinks.length}.`);
  return { errors, warnings: [] };
}

export function applyRunOverlay(nodes, runNodes = []) {
  const byNode = new Map(runNodes.map((node) => [node.nodeId, node]));
  return nodes.map((node) => {
    const run = byNode.get(node.id);
    return run ? { ...node, data: { ...node.data, run: { taskId: run.taskId, status: run.status, isRunning: !!run.isRunning } } } : node;
  });
}
