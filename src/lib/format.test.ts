import { describe, expect, it } from 'vitest';
import { formatBytes } from './format';
import { treemap } from '../pages/Explorer';
import type { FileEntry } from './types';

const entry=(name:string,size:number,accounted=true):FileEntry=>({path:`/fixture/${name}`,parent:'/fixture',name,kind:'file',logical_bytes:size,allocated_bytes:size,modified_unix:null,category:'other',classification_reason:'Fixture',file_count:1,identity:null,accounted});
describe('storage units',()=>{
  it('distinguishes decimal storage units from binary units',()=>{
    expect(formatBytes(1_000_000_000,'decimal')).toBe('1 Go');
    expect(formatBytes(1_073_741_824,'binary')).toBe('1 Gio');
    expect(formatBytes(0)).toBe('0 o');
  });
  it('does not display invalid measurements as real storage',()=>{
    expect(formatBytes(-1)).toBe('Non disponible');
    expect(formatBytes(Number.NaN)).toBe('Non disponible');
  });
});
describe('measured treemap layout',()=>{
  it('preserves proportional area and does not count hard-link aliases',()=>{
    const tiles=treemap([entry('large',75),entry('small',25),entry('alias',75,false),entry('empty',0)]);
    expect(tiles).toHaveLength(2);
    for(const tile of tiles){
      expect(tile.width*tile.height).toBeCloseTo(tile.entry.logical_bytes/100*10_000);
      expect(tile.x+tile.width).toBeLessThanOrEqual(100);
      expect(tile.y+tile.height).toBeLessThanOrEqual(100);
    }
    expect(tiles.reduce((sum,tile)=>sum+tile.width*tile.height,0)).toBeCloseTo(10_000);
  });
  it('handles a volume with no measured entries',()=>expect(treemap([])).toEqual([]));
});
