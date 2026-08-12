import { useCallback, useEffect, useMemo, useState } from 'react';
import {
  addEdge,
  applyEdgeChanges,
  applyNodeChanges,
  Background,
  Controls,
  MiniMap,
  ReactFlow,
  ReactFlowProvider,
} from '@xyflow/react';
import '@xyflow/react/dist/style.css';
import AgentNode from './AgentNode';
import EdgeConditionPopover from './EdgeConditionPopover';
import { applyRunOverlay, canvasToGraph, graphToCanvas } from './lib/flowGraph';

const nodeTypes = { agent: AgentNode };
const edgeTypes = { condition: EdgeConditionPopover };

function Canvas({ graph, agents, runNodes, onChange, onSelect, onOpenTask }) {
  const initial = useMemo(() => graphToCanvas(graph), [graph]);
  const [nodes, setNodes] = useState(initial.nodes);
  const [edges, setEdges] = useState(initial.edges);
  const [viewport, setViewport] = useState(initial.viewport);
  const agentMap = useMemo(() => new Map(agents.map((agent) => [agent.id, agent])), [agents]);

  const decorate = useCallback((baseNodes) => applyRunOverlay(baseNodes.map((node) => ({
    ...node,
    data: { ...node.data, agent: agentMap.get(node.data.agentId) },
  })), runNodes), [agentMap, runNodes]);

  useEffect(() => {
    const next = graphToCanvas(graph);
    setNodes(next.nodes);
    setEdges(next.edges);
    setViewport(next.viewport);
  }, [graph]);

  const emit = useCallback((nextNodes, nextEdges, nextViewport = viewport) => {
    onChange(canvasToGraph(nextNodes, nextEdges, nextViewport));
  }, [onChange, viewport]);

  const onNodesChange = useCallback((changes) => {
    setNodes((current) => {
      const next = applyNodeChanges(changes, current);
      emit(next, edges);
      return next;
    });
  }, [edges, emit]);
  const onEdgesChange = useCallback((changes) => {
    setEdges((current) => {
      const next = applyEdgeChanges(changes, current);
      emit(nodes, next);
      return next;
    });
  }, [emit, nodes]);
  const onConnect = useCallback((connection) => {
    setEdges((current) => {
      const next = addEdge({ ...connection, type: 'condition', label: 'on_success', data: { condition: 'on_success' } }, current);
      emit(nodes, next);
      return next;
    });
  }, [emit, nodes]);
  const onConditionChange = useCallback((id, condition) => {
    setEdges((current) => {
      const next = current.map((edge) => edge.id === id ? { ...edge, label: condition, data: { ...edge.data, condition } } : edge);
      emit(nodes, next);
      return next;
    });
  }, [emit, nodes]);

  const renderedEdges = edges.map((edge) => ({ ...edge, data: { ...edge.data, onConditionChange } }));
  return (
    <ReactFlow
      nodes={decorate(nodes)}
      edges={renderedEdges}
      nodeTypes={nodeTypes}
      edgeTypes={edgeTypes}
      onNodesChange={onNodesChange}
      onEdgesChange={onEdgesChange}
      onConnect={onConnect}
      onNodeClick={(_, node) => onSelect?.({ type: 'node', id: node.id })}
      onNodeDoubleClick={(_, node) => node.data.run?.taskId && onOpenTask?.(node.data.run.taskId)}
      onEdgeClick={(_, edge) => onSelect?.({ type: 'edge', id: edge.id })}
      onPaneClick={() => onSelect?.(null)}
      onMoveEnd={(_, nextViewport) => { setViewport(nextViewport); emit(nodes, edges, nextViewport); }}
      defaultViewport={viewport}
      fitView={!graph.viewport?.zoom}
      deleteKeyCode={['Backspace', 'Delete']}
      minZoom={0.25}
      maxZoom={1.8}
      colorMode="dark"
    >
      <Background color="#3d372e" gap={24} size={1} />
      <MiniMap pannable zoomable nodeColor={(node) => node.data.agent?.color || '#736858'} className="!bg-surface-950" />
      <Controls className="!border-surface-700 !bg-surface-900 !fill-surface-200" />
    </ReactFlow>
  );
}

export default function FlowCanvas(props) {
  return <ReactFlowProvider><Canvas {...props} /></ReactFlowProvider>;
}
