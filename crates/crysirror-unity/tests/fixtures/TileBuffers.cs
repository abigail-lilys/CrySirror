// SPDX-License-Identifier: MPL-2.0
// Setting blocks of tiles, and the native tile arrays of 6000.6.
using System;
using Unity.Collections;
using UnityEngine;
using UnityEngine.Tilemaps;

public static class Probe {
    static void Check(bool ok, string what) {
        if (!ok) throw new Exception(what);
    }

    public static int Run() {
        var grid = new GameObject("grid", typeof(Grid));
        var go = new GameObject("map", typeof(Tilemap));
        go.transform.SetParent(grid.transform, false);
        var map = go.GetComponent<Tilemap>();
        var sprite = Sprite.Create(new Texture2D(16, 16), new Rect(0, 0, 16, 16), Vector2.zero, 16);
        var a = ScriptableObject.CreateInstance<Tile>();
        a.sprite = sprite;
        var b = ScriptableObject.CreateInstance<Tile>();
        b.sprite = sprite;
        map.SetTilesBlock(new BoundsInt(1, 1, 0, 2, 2, 1), new TileBase[] { a, null, b, a });
        Check(map.GetTile(new Vector3Int(1, 1, 0)) == a && map.GetTile(new Vector3Int(2, 1, 0)) == null, "block row 1");
        Check(map.GetTile(new Vector3Int(1, 2, 0)) == b && map.GetTile(new Vector3Int(2, 2, 0)) == a, "block row 2");
#if R6000_6
        foreach (var allocator in new[] { Allocator.Temp, Allocator.Domain, Allocator.Persistent }) {
            var tiles = map.GetTiles(new BoundsInt(1, 1, 0, 2, 2, 1), allocator);
            Check(tiles.Length == 4 && tiles[0] == a && tiles[1] == null && tiles[2] == b, "tiles " + allocator);
            map.SetTilesBlock(new BoundsInt(5, 5, 0, 2, 2, 1), tiles);
            Check(map.GetTile(new Vector3Int(5, 6, 0)) == b, "block of buffer");
            tiles.Dispose();
        }
        var used = map.GetUsedTiles(Allocator.Persistent);
        Check(used.Length == 2, "used tiles " + used.Length);
        used.Dispose();
        var sprites = map.GetUsedSprites(Allocator.Persistent);
        Check(sprites.Length == 1 && sprites[0] == sprite, "used sprites");
        sprites.Dispose();

        Tilemap.PositionArray cells;
        Tilemap.TileArray found;
        int count = map.GetTiles(new BoundsInt(1, 1, 0, 2, 2, 1), out cells, out found, Allocator.Persistent, true);
        Check(count == 3 && cells[1] == new Vector3Int(1, 2, 0) && found[1] == b, "tiles within bounds " + count);
        var at = new NativeArray<Vector3Int>(3, Allocator.Temp);
        var colors = new NativeArray<Color>(3, Allocator.Temp);
        var transforms = new NativeArray<Matrix4x4>(3, Allocator.Temp);
        for (int i = 0; i < 3; i++) {
            at[i] = new Vector3Int(10 + i, 0, 0);
            colors[i] = Color.green;
            transforms[i] = Matrix4x4.Translate(new Vector3(i, 7, 0));
        }
        map.SetTiles(at, found);
        Check(map.GetTile(new Vector3Int(11, 0, 0)) == b, "tiles of buffer");
        map.SetTiles(at, found, colors, transforms, true);
        Check(map.GetColor(at[2]) == Color.green && map.GetTransformMatrix(at[2]).m03 == 2 && map.GetTransformMatrix(at[2]).m13 == 7, "tile changes");
        cells.Dispose();
        found.Dispose();

        Check(map.GetTileEntityId(at[1]) == b.GetEntityId(), "entity id");
        var ids = new NativeArray<EntityId>(3, Allocator.Temp);
        map.GetTileEntityIdsFromOffsets(new Vector3Int(1, 0, 0), at, ids);
        Check(ids[0] == b.GetEntityId() && ids[2] == EntityId.None, "ids by offset");
        map.GetTileEntityIdsFromBlockOffset(new Vector3Int(2, 2, 0), new BoundsInt(-1, -1, 0, 3, 1, 1), ids);
        Check(ids[0] == a.GetEntityId() && ids[1] == EntityId.None, "ids by block");
#endif
        return 1;
    }
}
