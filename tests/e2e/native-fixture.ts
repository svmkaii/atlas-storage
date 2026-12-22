import type { Page } from '@playwright/test';
import type { FileEntry, ScanSummary, Volume } from '../../src/lib/types';

// ONLY a browser test transport. The production app has no fixture mode or fake disks.
export const volumes: Volume[] = [
  { id: 'fixture-volume-c', name: 'Volume de test C', mountPoint: 'C:\\AtlasFixture\\', totalBytes: 100_000_000_000, freeBytes: 40_000_000_000, fileSystem: 'NTFS', physicalDiskId: null, mediaType: null },
  { id: 'fixture-volume-d', name: 'Volume de test D', mountPoint: 'D:\\AtlasFixture\\', totalBytes: 200_000_000_000, freeBytes: 150_000_000_000, fileSystem: 'NTFS', physicalDiskId: null, mediaType: null },
];

const testFile = (volume: Volume, name: string, bytes: number): FileEntry => ({
  path: volume.mountPoint + name, parent: volume.mountPoint, name, kind: 'file',
  logical_bytes: bytes, allocated_bytes: bytes, modified_unix: 1_800_000_000,
  category: 'documents', classification_reason: 'Fixture de test : extension .txt',
  file_count: 1, identity: 'fixture-id-' + volume.id + '-' + name, accounted: true,
});

export const files = volumes.map((volume, i) => testFile(volume, i === 0 ? 'uniquement-C.txt' : 'uniquement-D.txt', (i + 1) * 1_000_000));
export const snapshots: ScanSummary[] = volumes.map((volume, i) => ({
  id: 'fixture-scan-' + volume.id, volume_id: volume.id, root: volume.mountPoint,
  started_unix: 1_800_000_000, finished_unix: 1_800_000_001, status: 'complete',
  files_seen: 1, directories_seen: 1, logical_bytes: files[i].logical_bytes,
  allocated_bytes: files[i].allocated_bytes, inaccessible_count: 0, skipped_links: 0,
  categories: [{ category: 'documents', logical_bytes: files[i].logical_bytes, file_count: 1 }],
  largest_files: [files[i]], largest_directories: [], errors: [],
}));

export async function installNativeFixture(page: Page, options: { scanError?: string; delayedScan?: boolean; delayedLatest?: boolean; freshScan?: boolean; cancelledDuplicates?: boolean; hierarchicalFiles?: boolean; recoveryFixture?: boolean; delayedRestore?:boolean } = {}) {
  const directory: FileEntry = {
    ...files[0], path: volumes[0].mountPoint + 'captures', name: 'captures', kind: 'directory',
    logical_bytes: 2_000_000_000, allocated_bytes: 2_000_000_000, category: 'other', identity: null,
  };
  const child: FileEntry = {
    ...files[0], path: directory.path + '\\captures-video.mp4', parent: directory.path, name: 'captures-video.mp4',
    logical_bytes: 2_000_000_000, allocated_bytes: 2_000_000_000, category: 'videos', identity: 'fixture-nested-video',
  };
  const fixtureFiles = options.hierarchicalFiles ? [...files, directory, child] : files;
  const fixtureSnapshots = options.hierarchicalFiles ? snapshots.map((snapshot, index) => index === 0 ? {
    ...snapshot, files_seen: 2, directories_seen: 2, logical_bytes: snapshot.logical_bytes + child.logical_bytes,
    allocated_bytes: (snapshot.allocated_bytes ?? 0) + child.logical_bytes,
    categories: [...snapshot.categories, { category: child.category, logical_bytes: child.logical_bytes, file_count: 1 }],
    largest_files: [child, ...snapshot.largest_files], largest_directories: [directory],
  } : snapshot) : snapshots;
  await page.addInitScript(({ fixtureVolumes, fixtureFiles, fixtureSnapshots, scanError, delayedScan, delayedLatest, freshScan, cancelledDuplicates, recoveryFixture, delayedRestore }) => {
    const calls: { command: string; args?: Record<string, unknown> }[] = [];
    const callbacks = new Map<number, (payload: unknown) => void>();
    const failedScans = new Map<string, { snapshot: ScanSummary; entries: FileEntry[] }>();
    let callbackId = 1;
    const latestWaiters: (() => void)[] = [];
    let fixtureRestored=false;
    let fixtureFirstRestored=false;
    let fixtureRecoveryCancelled=false;
    Object.assign(window, {
      __ATLAS_TEST_CALLS__: calls,
      __ATLAS_TEST_RELEASE_LATEST__: () => { for (const resolve of latestWaiters) resolve(); },
      __TAURI_EVENT_PLUGIN_INTERNALS__: { unregisterListener: () => {} },
      __TAURI_INTERNALS__: {
        metadata: { currentWindow: { label: 'main' }, currentWebview: { label: 'main' } },
        transformCallback(callback: (payload: unknown) => void) { const id = callbackId++; callbacks.set(id, callback); return id; },
        unregisterCallback(id: number) { callbacks.delete(id); },
        async invoke(command: string, args: Record<string, unknown> = {}) {
          calls.push({ command, args });
          if (command === 'list_volumes') return fixtureVolumes;
          if (command === 'capabilities') return { platform: 'windows-test-fixture', quarantine: Boolean(recoveryFixture), reason: recoveryFixture?null:'Protection contre les courses de chemins non validée.' };
          if (command === 'latest_snapshot') {
            const snapshot = failedScans.get(String(args.volumeId))?.snapshot ?? fixtureSnapshots.find(scan => scan.volume_id === args.volumeId) ?? null;
            if (delayedLatest) return new Promise(resolve => latestWaiters.push(() => resolve(snapshot)));
            return snapshot;
          }
          if (command === 'list_applications') return { applications: [], games: [], warnings: ['Inventaire isolé de test'], supported: true };
          if (command === 'list_evidence_applications') return [];
          if (command === 'hardware_health') return {
            supported:true,sampledUnix:1800000004,source:'windows_storage_provider',warnings:['Le pilote isolé de test ne fournit pas les compteurs matériels.'],cancelled:false,timedOut:false,
            devices:[{storageDeviceId:'isolated-storage-device',uniqueId:null,physicalDiskIds:[],name:'Disque physique isolé de test',mediaType:'unknown',busType:null,healthStatus:'unknown',operationalStatus:[],temperatureCelsius:null,wearPercentUsed:null,powerOnHours:null,readErrorsUncorrected:null,writeErrorsUncorrected:null,counterWarning:'Ces valeurs ne sont pas fournies dans cette fixture.'}],
          };
          if (command === 'plugin:event|listen') return callbackId++;
          if (command === 'plugin:event|unlisten') return null;
          if (command === 'start_scan') {
            const snapshot = fixtureSnapshots.find(scan => scan.volume_id === args.volumeId) ?? null;
            if (scanError) {
              if (snapshot) {
                const file = fixtureFiles.find(entry => entry.parent === snapshot.root && entry.kind === 'file')!;
                const suffix = snapshot.volume_id === fixtureVolumes[0].id ? 'C' : 'D';
                const entries = Array.from({ length: 7 }, (_, index): FileEntry => ({
                  ...file, name: `partiel-${suffix}-${index + 1}.txt`, path: snapshot.root + `partiel-${suffix}-${index + 1}.txt`,
                  logical_bytes: (index + 1) * 1_000_000, allocated_bytes: (index + 1) * 1_000_000,
                  identity: `fixture-partial-${suffix}-${index + 1}`,
                }));
                const bytes = entries.reduce((sum, entry) => sum + entry.logical_bytes, 0);
                failedScans.set(snapshot.volume_id, { entries, snapshot: {
                  ...snapshot, id: snapshot.id + '-failed', status: 'failed', finished_unix: 1_800_000_002,
                  files_seen: entries.length, directories_seen: 1, logical_bytes: bytes, allocated_bytes: bytes,
                  categories: [{ category: 'documents', logical_bytes: bytes, file_count: entries.length }],
                  largest_files: [...entries].reverse(), largest_directories: [], inaccessible_count: 1,
                  errors: [{ path: snapshot.root, message: scanError, kind: 'test-error' }],
                } });
              }
              throw new Error(scanError);
            }
            const result = snapshot && freshScan ? { ...snapshot, id: snapshot.id + '-fresh', largest_files: [{ ...snapshot.largest_files[0], name: 'nouveau-C.txt', path: snapshot.root + 'nouveau-C.txt' }] } : snapshot;
            if (delayedScan) return new Promise(resolve => Object.assign(window, { __ATLAS_TEST_RELEASE_SCAN__: () => resolve(result) }));
            return result;
          }
          if (command === 'cancel_scan') return null;
          if (command === 'preview_quarantine') {
            const scan = fixtureSnapshots.find(item => item.id === args.scanId);
            const requested = args.paths as string[];
            const items = fixtureFiles.filter(file => requested.includes(file.path)).map(file => ({ path: file.path, logical_bytes: file.logical_bytes }));
            return { token: 'fixture-preview-token', root: scan?.root, items, total_bytes: items.reduce((sum, item) => sum + item.logical_bytes, 0), warnings: ['Prévisualisation isolée de test, aucune mutation disponible.'], expires_unix: 1_900_000_000 };
          }
          if (command === 'query_entries') {
            const failed = [...failedScans.values()].find(item => item.snapshot.id === args.scanId);
            const scan = failed?.snapshot ?? fixtureSnapshots.find(item => item.id === args.scanId);
            const query = args.query as { text?: string; parent?: string; category?: string; min_bytes?: number; extension?: string; offset?: number; limit?: number } | undefined;
            const entries = (failed?.entries ?? fixtureFiles).filter(file => Boolean(scan && file.path.startsWith(scan.root)))
              .filter(file => !query?.parent || file.parent === query.parent)
              .filter(file => !query?.text || file.name.toLowerCase().includes(query.text.toLowerCase()) || file.path.toLowerCase().includes(query.text.toLowerCase()))
              .filter(file => !query?.category || (file.kind === 'file' && file.category === query.category))
              .filter(file => !query?.min_bytes || file.logical_bytes >= query.min_bytes)
              .filter(file => !query?.extension || (file.kind === 'file' && file.name.toLowerCase().endsWith('.' + query.extension.toLowerCase())))
              .sort((left, right) => right.logical_bytes - left.logical_bytes || left.path.localeCompare(right.path));
            return { entries: entries.slice(query?.offset ?? 0, (query?.offset ?? 0) + (query?.limit ?? 100)), total: entries.length };
          }
          if (command === 'list_history') return args.volumeId ? fixtureSnapshots.filter(scan => scan.volume_id === args.volumeId) : fixtureSnapshots;
          if (command === 'uninstall_history') return [];
          if (command === 'list_recovery') return recoveryFixture?[{id:'isolated-recovery-operation',kind:'quarantine',status:'completed',logical_bytes:fixtureFiles[0].logical_bytes*(delayedRestore?2:1),space_freed_bytes:0,created_unix:1800000002,items:[{original_path:fixtureFiles[0].path,quarantine_path:fixtureVolumes[0].mountPoint+'fixture-quarantine\\entry',state:fixtureRestored||fixtureFirstRestored?'restored':'quarantined',error:null},...(delayedRestore?[{original_path:fixtureVolumes[0].mountPoint+'restant-C.txt',quarantine_path:fixtureVolumes[0].mountPoint+'fixture-quarantine\\entry-remaining',state:fixtureRestored?'restored':'quarantined',error:null}]:[])]}]:[];
          if (command === 'restore_quarantine' && recoveryFixture) {
            const finish=()=>{fixtureRestored=!fixtureRecoveryCancelled;fixtureFirstRestored=true;return {id:'isolated-restore-result',kind:'restore',status:fixtureRestored?'completed':'partial',logical_bytes:fixtureFiles[0].logical_bytes,space_freed_bytes:0,created_unix:1800000003,items:[{original_path:fixtureFiles[0].path,state:'restored',error:null},...(delayedRestore?[{original_path:fixtureVolumes[0].mountPoint+'restant-C.txt',state:fixtureRecoveryCancelled?'cancelled':'restored',error:fixtureRecoveryCancelled?'Arrêt demandé avant le déplacement.':null}]:[])]};};
            if(delayedRestore)return new Promise(resolve=>Object.assign(window,{__ATLAS_TEST_RELEASE_RESTORE__:()=>resolve(finish())}));
            return finish();
          }
          if (command === 'cancel_recovery' && recoveryFixture) {fixtureRecoveryCancelled=true;return null;}
          if (command === 'find_duplicates') return { groups: [], files_examined: 0, issues: [], cancelled: Boolean(cancelledDuplicates), truncated: false };
          throw new Error('Commande inattendue dans la fixture de test : ' + command);
        },
      },
    });
  }, { fixtureVolumes: volumes, fixtureFiles, fixtureSnapshots, ...options });
}

export async function nativeCalls(page: Page) {
  return page.evaluate(() => (window as unknown as { __ATLAS_TEST_CALLS__: { command: string; args: Record<string, unknown> }[] }).__ATLAS_TEST_CALLS__);
}
