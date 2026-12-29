// SPDX-License-Identifier: MPL-2.0
using System;
using UnityEngine;
using UnityEngine.Tilemaps;

public static class Probe {
    static void Check(bool ok, string what) {
        if (!ok) throw new Exception(what);
    }

    public static int Run() {
        var grid = new GameObject("grid", typeof(Grid));
        var go = new GameObject("map", typeof(Tilemap), typeof(TilemapRenderer));
        go.transform.SetParent(grid.transform, false);
        var map = go.GetComponent<Tilemap>();
        var sprite = Sprite.Create(new Texture2D(16, 16), new Rect(0, 0, 16, 16), new Vector2(0.5f, 0.5f), 16);
        var tile = ScriptableObject.CreateInstance<Tile>();
        tile.sprite = sprite;
        tile.color = Color.red;
        var other = ScriptableObject.CreateInstance<Tile>();
        other.sprite = sprite;

        map.SetTile(new Vector3Int(0, 0, 0), tile);
        map.SetTile(new Vector3Int(3, 2, 0), other);
        Check(map.GetTile(new Vector3Int(0, 0, 0)) == tile && map.HasTile(new Vector3Int(3, 2, 0)), "get");
        Check(map.GetTile(new Vector3Int(1, 0, 0)) == null && !map.HasTile(new Vector3Int(1, 0, 0)), "empty");
        Check(map.GetSprite(new Vector3Int(0, 0, 0)) == sprite, "sprite");
        Check(map.GetColor(new Vector3Int(0, 0, 0)) == Color.red, "color");
        Check(map.cellBounds.size.x == 4 && map.cellBounds.size.y == 3, "bounds " + map.cellBounds);
        Check(map.GetUsedTilesCount() == 2, "used tiles");
        Check(map.GetCellCenterWorld(new Vector3Int(3, 2, 0)) == new Vector3(3.5f, 2.5f, 0), "center " + map.GetCellCenterWorld(new Vector3Int(3, 2, 0)));
        Check(map.WorldToCell(new Vector3(3.9f, 2.1f, 0)) == new Vector3Int(3, 2, 0), "cell");

        map.BoxFill(new Vector3Int(0, 0, 0), tile, 0, 0, 1, 1);
        Check(map.GetTile(new Vector3Int(1, 1, 0)) == tile, "box fill");
        var block = map.GetTilesBlock(new BoundsInt(0, 0, 0, 2, 2, 1));
        Check(block.Length == 4 && block[3] == tile, "block");
        map.SwapTile(tile, other);
        Check(map.GetTile(new Vector3Int(0, 0, 0)) == other && !map.ContainsTile(tile), "swap");

        var collider = go.AddComponent<TilemapCollider2D>();
        Check(Physics2D.OverlapPoint(new Vector2(0.5f, 0.5f)) == collider, "collider");
        Check(Physics2D.OverlapPoint(new Vector2(2.5f, 2.5f)) == null, "hole");
        Check(sprite.bounds.size.x == 1, "sprite size " + sprite.bounds);
        map.SetTile(new Vector3Int(3, 2, 0), null);
        map.CompressBounds();
        Check(map.cellBounds.size.x == 2 && map.cellBounds.size.y == 2, "compress");
        Check(map.localBounds.size.x == 2, "local bounds");
        var copy = UnityEngine.Object.Instantiate(grid).GetComponentInChildren<Tilemap>();
        Check(copy != map && copy.GetTile(new Vector3Int(1, 1, 0)) == other, "clone");
        map.ClearAllTiles();
        Check(map.GetUsedTilesCount() == 0 && copy.GetUsedTilesCount() == 1, "clear");
        return 1;
    }
}
