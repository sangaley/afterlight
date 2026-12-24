# Music

Drop a track in here with one of these names (`.ogg` or `.mp3`, not `.wav`)
and the game plays it. No code changes; restart the game to pick it up.

| File      | When it plays                                   | If missing, uses |
|-----------|--------------------------------------------------|------------------|
| `menu`    | Main menu                                        | silence          |
| `station` | Docked                                           | `calm`           |
| `calm`    | Flying, early in the story                       | silence          |
| `tension` | Flying, later in the story                       | `calm`           |
| `combat`  | Enemies firing near you, until 14 s after        | `tension`        |
| `ending`  | The ending                                       | `tension`        |

Tracks loop whole, so the end should run into the start. They crossfade: 1.5 s
into a fight, about 5 s otherwise. The MUSIC slider sets their level.
