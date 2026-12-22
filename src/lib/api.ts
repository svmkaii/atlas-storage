import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import type { Capabilities, DiffPage, DuplicateReport, Inventory, LeftoverCandidate, Progress, QueryResult, RecoveryOperation, RecoveryPlan, ScanSummary, SearchQuery, UninstallOutcome, UninstallPlan, Volume } from './types';

export const isNative = typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window;
export async function call<T>(command: string, args?: Record<string, unknown>): Promise<T> {
  if (!isNative) throw new Error('Cette opération nécessite l’application desktop ATLAS. La version navigateur ne peut pas accéder à vos disques.');
  return invoke<T>(command, args);
}
export const api = {
  volumes: () => call<Volume[]>('list_volumes'),
  inventory: () => call<Inventory>('list_applications'),
  evidence:()=>call<import('./types').InstalledApp[]>('list_evidence_applications'),
  latest: (volumeId: string) => call<ScanSummary | null>('latest_snapshot', {volumeId}),
  start: (volumeId: string, root: string, exclusions: string[]) => call<ScanSummary>('start_scan', {volumeId, root, exclusions}),
  cancel: (scanId: string) => call<void>('cancel_scan', {scanId}),
  entries: (scanId: string, query: SearchQuery) => call<QueryResult>('query_entries', {scanId, query}),
  history: (volumeId?: string) => call<ScanSummary[]>('list_history', {volumeId: volumeId || null}),
  compare:(beforeId:string,afterId:string,offset=0)=>call<DiffPage>('compare_scans',{beforeId,afterId,offset,limit:50}),
  duplicates: (scanId: string, minBytes: number) => call<DuplicateReport>('find_duplicates', {scanId, minBytes}),
  capabilities:()=>call<Capabilities>('capabilities'),
  cleaning:(scanId:string,offset=0,limit=50)=>call<import('./types').CleaningCatalog>('cleaning_catalog',{scanId,offset,limit}),
  hardware:()=>call<import('./types').HardwareReport>('hardware_health'),
  preview: (scanId: string, paths: string[]) => call<RecoveryPlan>('preview_quarantine', {scanId, paths}),
  quarantine: (token: string) => call<RecoveryOperation>('quarantine', {token}),
  cancelRecovery:()=>call<void>('cancel_recovery'),
  recovery: () => call<RecoveryOperation[]>('list_recovery'),
  restore: (id: string) => call<RecoveryOperation>('restore_quarantine', {id}),
  uninstallPlan: (appId: string) => call<UninstallPlan>('prepare_uninstall', {appId}),
  uninstall: (planId: string) => call<UninstallOutcome>('launch_uninstall', {planId}),
  uninstallHistory:()=>call<import('./types').UninstallRecord[]>('uninstall_history'),
  leftovers:(appId:string)=>call<LeftoverCandidate[]>('inspect_leftovers',{appId}),
  export: (scanId: string, format: 'csv' | 'json') => call<{path:string;bytes:number}|null>('save_report', {scanId, format}),
  reveal: (scanId: string, path: string) => call<void>('open_path', {scanId,path}),
  onProgress: (callback: (progress: Progress) => void) => listen<Progress>('scan-progress', event => callback(event.payload)),
};
export function errorMessage(error: unknown): string { return error instanceof Error ? error.message : String(error); }
