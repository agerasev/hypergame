# Hypergame

Hypergame is a first-person triangle rasterizer for hyperbolic space.
Its Earth and three Suns are geodesic planes. Each Sun is separated from Earth, as in the original
[`hearth` example](https://github.com/agerasev/hypertrace/blob/20565c3ad9f441358e6a148b98416978133a85d7/main/examples/hearth.rs).
Three faceted horospheres form a sky Moon, a half-buried vault, and a hall
extending toward the horizon. The warm, red and blue Suns
each light the surfaces and air around them. Stars show through the dark sky.

[Play Hypergame in a WebGL2-capable browser](https://agerasev.github.io/hypergame/).
Click the game to focus it, walk with WASD or the arrow keys, drag to look,
and press Space to jump. Tab toggles mouse capture and Escape releases it.

To build the browser version, install Trunk and the `wasm32-unknown-unknown`
Rust target, then run `trunk build --release --locked --public-url ./`.
Serve the resulting `dist/` directory over HTTPS or localhost. The WebAssembly
binary embeds the demo configuration and plant models.

To play on the desktop, run from the repository root

```sh
cargo run --release -- --config config.toml
```

Walk with WASD or the arrow keys. Left-drag to look, or press Tab to capture
the mouse. The horizon stays level as you turn and look up or down. Press
Space to jump and scroll to change the field of view. Press F11 to toggle
fullscreen on the current monitor, R to reload the config, or Escape to close.

The upper-right mini-map shows Earth in the Poincaré disk with the same ground
material, sunlight and night fill as the main view. The arrow marks your feet
and points along your heading. Turning rotates the map, while looking up or
jumping keeps it level. Solid dots mark the Suns’ noon points. Each dot uses
the Sun’s disk color scaled so its brightest channel reaches full intensity.
Hollow hexagons mark the horospheres’ configured ground locations. Sun dots
are slightly wider and draw over the hexagons where they overlap. The disk
covers the entire plane. Distant icons move just far enough inward to stay visible.

Under `[view]`, set `show_minimap = false` to hide the map, or change
`minimap_scale` to resize it. The default is `1.0`. A value of `1.5` makes
the diameter 50% larger, up to the window’s shorter side. Press **R** to
apply either setting.

The window title shows FPS, position (`pos`) and viewing direction (`dir`).
Both triples use `(x, y, z)` order. In `pos`, `x` and `y` are the Fermi ground
coordinates used by `spawn_ground`, and `z` is eye height above Earth, including
any jump. All three distances are in curvature radii. The `dir` unit vector gives
the viewing direction along the local ground axes and the upward normal.
At zero yaw and pitch, +X points right, +Y points forward and +Z points up.
Positive yaw turns left about the local Earth normal. Positive pitch looks up.
FPS counts presented frames over half-second intervals of wall time.

Switching focus away pauses movement, jumps and rendering, and releases mouse
capture. Returning to the window resumes play from the paused position.

The observer has an upright capsule starting at their feet. Its height defaults to eye height. Walking moves the feet backward
relative to the body. Friction with Earth pushes the walker forward. On release
the feet stop moving relative to the body, so friction slows the walker. `walk_speed`
sets the commanded foot speed. Available grip and air drag determine travel speed. Gravity
pulls along the Earth normal, and a damped spring supports landings.
Space sets the upward velocity to `observer.jump_velocity` when the feet touch
Earth or the capsule touches a supporting obstacle. Gravity and air drag
determine how high the walker rises. Walking input takes effect on Earth contact.

Tree trunks have rounded ends and scale with the bark mesh and the individual
tree's growth. By default, foliage and grass are passable. Visible horosphere faces are solid from
both sides. The observer can pass through an opening wide enough for the capsule.
An exposed edge band uses its configured width as the diameter of a rounded rail.

## Configuring a world

Pass a TOML file with `--config` on every launch. Copy [config.toml](config.toml)
to make another world. World settings and material tables are required. Within
a material table, list only the terms that contribute. The game reports unknown
keys and missing required fields when loading the file. Light colors specify the final
linear RGB radiance. Values above one are valid. Distances and speeds use
curvature radii and seconds.

To try an edit while walking, save the file and press **R**. Hypergame rebuilds
the world around your current ground position and heading. An airborne observer
keeps their height above the ground and vertical velocity, so changing gravity
affects the rest of the flight. Changing standing eye height shifts the view,
and a tighter pitch limit clamps it. Edited spawn coordinates and angles take
effect the next time you launch the game. If a reload fails, the current world
stays playable and the terminal reports the error. Correct the file and press **R** again.

| Section | Settings |
| --- | --- |
| `earth` | Earth material and ground grid |
| `[[horospheres]]` | Ground location, signed height, rotation, hexagon edge length, face and edge materials |
| `[[suns]]` | One Sun's ground location, perpendicular gap, disk, surface and air radiances, daytime ambient response and vegetation |
| `physics` | Earth friction, walking response, support slope, ground and obstacle springs, contact margins and settling tolerances |
| `ambient` | Shared night fill radiance |
| `atmosphere` | Air layer thickness and background sky radiance |
| `stars` | Stars per square curvature radius, seed, range of gaps above Earth, two RGB colors |
| `vegetation` | Placement seed, night densities and size ranges, shapes, vertex colors and materials |
| `observer`, `view` | Spawn, yaw and pitch, eye height, walk speed, jump velocity, gravity, air friction, window size, field of view, near clip, mouse sensitivity and frame time limit |

Give each Sun a `[[suns]]` entry (up to three), or set `suns = []` at the
top of the file for a world with only night ambient. Suns, horospheres and the observer
use Fermi ground coordinates. For `[x, y]`, travel the signed distance `x`
along Earth's reference geodesic, then `y` along the perpendicular geodesic
there. Each Sun's `distance` is its perpendicular gap above that ground point.
To migrate a config from the previous Y-up frame, negate the second component
of `observer.spawn_ground` and of each object’s `ground_offset`.
Keep a Sun that contributes air scattering above the air layer. Set `jump_velocity = 0`
to disable jumping, or set `stars.density = 0` for a starless sky.
The optional `observer.air_friction` defaults to `1.5` per second. It applies
linear drag on all three velocity components. Set it to zero for drag-free motion.
Jump velocity uses curvature radii per second. Worlds that specify the older
`jump_height` setting load with the equivalent velocity for their gravity and air drag.

`reflection` weights light arriving on the visible side, `transmission` weights
light arriving on the opposite side, and `emission` adds the surface's own
light. The fourth term, `ambient`, multiplies the shared night fill and each
Sun’s daytime fill, channel by channel. Each term takes a linear RGB triple
with finite, nonnegative components. Values above one are allowed. Omitting a
term gives it zero response. For example, this face reflects gray sunlight
and glows faintly blue on its exterior.

```toml
[horospheres.faces.exterior]
ambient = [0.4, 0.3, 0.2]
reflection = [0.76, 0.76, 0.74]
emission = [0.004, 0.008, 0.02]
```

Materials on colored meshes also multiply by the vertex color. The supplied
grass uses `material.transmission = [0.22, 0.22, 0.22]` so transmitted light
takes on the blade’s color. Deciduous trees have a `bark` color and a `foliage`
color. Pines have a `bark` color and three foliage tiers named `foliage.lower`,
`foliage.middle` and `foliage.upper`. Grass blades use `colors.root`,
`colors.middle` and `colors.tip` under `vegetation.grass`.

### Tuning movement and contact

Press **R** to apply physics and collider edits. Each new field is optional. The
sample world lists the defaults and units, including the advanced solver settings. [Sample configuration](config.toml)

| Setting | Effect |
| --- | --- |
| `physics.walk_response` | Tangential force per unit of foot slip. Higher values reach the available grip at smaller slip speeds. |
| `physics.ground_friction` | Dimensionless Earth grip coefficient (default 1). The maximum traction is this coefficient times the compressive ground force. Zero disables ground propulsion and braking. The low-gravity demo uses 8. |
| `physics.ground`, `physics.obstacles` | Each spring has a `stiffness` in 1/s² and a `damping_ratio`. The latter sets the normal damping coefficient to `2 × damping_ratio × √stiffness` in 1/s. A ratio of 1 gives critical damping for the spring. Lower values permit more rebound. The obstacle spring acts on trunks, facets and rails. |
| `physics.speed_stiffening` | Raises the obstacle stiffness at high speed. Zero uses the configured obstacle stiffness at every speed. |
| `physics.min_support_normal_z` | Minimum upward component of a supporting contact. A value of 0.5 permits jumping from slopes up to 60 degrees. |
| `observer.collider_height`, `observer.collider_radius_fraction` | Total capsule height in curvature radii and radius as a fraction of that height. A fraction of 0.5 makes a sphere. |
| `physics.solver` | Sets the contact search margin and tolerances for coming to rest. |

While surfaces touch, the outward acceleration is `max(0, preload + stiffness × penetration − damping × outward_speed)`.
Earth's preload balances gravity when the feet rest on the surface. Obstacles have zero preload.
The same law applies during landing and takeoff. Ground friction acts along the Earth surface.

Physics advances once per frame by the smaller of the elapsed time and
`view.max_frame_seconds`. Excess time is discarded. The frame uses one `phy`
RK4 update with an implicit spring response for contacts. Drag and traction
also use an implicit update when their response is too fast for RK4 at the
current frame duration. Older configs with a spring `frequency`
load with `stiffness = frequency²`. Previous adaptive substep settings are ignored.

Each vegetation species accepts a `collider` table. Set `enabled = false` to
make the species passable. Supply `height` and `radius` in curvature radii
for a full-grown plant. Both dimensions scale with each instance's growth.
For OBJ models, omitted dimensions come from `mesh_part` (default `"bark"`).
The height comes from the top of the part and the radius from vertices in the
lowest `base_fraction` of its height (default `0.01`). Plants without a bark part
and procedural grass can use a capsule with both dimensions specified.

For each horosphere, `faces.collidable` and `edges.collidable` override whether
the corresponding part blocks movement. By default each part uses the presence
of a material on either side. `edges.collision_width` sets the rail diameter in
curvature radii and defaults to `edges.width`. Periodic face openings also apply
to collisions.

### Plant models

The demo adds dead trees in the night and under the Suns, cacti around the red
Sun, and silver fans around the blue Sun. Each has its own size, part colors,
material, and ecology in TOML.

![Dead tree, ribbed cactus, and silver fan in neutral light, from left to right](assets/plants/preview.jpg)

The [plant assets](assets/plants) are Wavefront OBJ meshes. Author them with
+Z up and the root at the origin. A tree, cactus or fan of unit height scales
to its configured `height`. OBJ object names select palette entries. For
example, the cactus has parts named `skin`, `ribs` and `flower`. The grass OBJ
contains one bent blade. Its local X, Y and Z scale with spread, width and
height respectively. Its texture V coordinate blends the root, middle and
tip colors at 0, 0.5 and 1. The loader repeats the blade according to `blades`.

The demo sets `vegetation.model_dir = "assets/plants"`, relative to the TOML
file. Edit an OBJ and press **R** to reload it. Omitting `model_dir` uses the
copies embedded in the binary. Hypergame reads the geometry with `tobj`
and uploads one indexed Wgame mesh per configured species.

## Permanent day and night

Each Sun has a permanent noon at the foot of its perpendicular to Earth.
As you walk away, its disk shrinks and approaches the horizon.

Each `[[suns]]` entry can set a distance cutoff for the first-person view.

- `glow_switch_distance = 6.0` uses full surface lighting and whole-view
  atmospheric scattering while the observer’s foot on Earth is within 6
  curvature radii of the Sun’s noon point. At or beyond that distance, the
  Sun stops lighting surfaces and its glow is drawn on one rectangle.
  Omit the cutoff to keep full lighting and whole-view scattering everywhere.
- `glow_rect_half_size = [4.0, 2.5]` sets the horizontal and vertical radii
  of the glow bounds in curvature radii. These are also the defaults. The
  rectangle is centered on the noon point. Its width covers a ball of radius
  4 there, and its height covers a ball of radius 2.5. At eye-to-noon distance
  `d`, each radius `r` gives an angular half-size of `asin(sinh(r) / sinh(d))`.
  If the eye is inside or on either ball, scattering covers the whole view.

Inside the rectangle each pixel evaluates the same scattering integral as
the close view, up to the nearest opaque surface, including attenuation
by horosphere fog. The luminous Sun disk has its own geometry and depth.
On GPUs without blendable half-float render targets, the atmospheric shader
evaluates distant glow across the whole view. The surface-lighting cutoff still applies.

Each Sun owns a `[suns.vegetation]` table with one Gaussian ground-distance
profile for each species it supports. Omit a species to give it no
contribution from that Sun, or set `vegetation = {}` on a Sun with no biome.
Each species also has a uniform night population with density `night_density`
and size range `night_size`. A Sun excludes this population from the ground
disk centered at its noon point with radius `night_radius`, in curvature radii.
Set the radius to zero to allow night plants right up to noon. The radius
only controls night plants. Sun-grown plants can extend beyond it.

At ground distance `r` from noon, the weight
`2^(−((r − peak_radius) / half_width)²)` times `peak_density` gives this
Sun's expected plants per square curvature radius. The same weight
interpolates both ends of their size range from `night_size`
to `peak_size`. Each plant draws its scale uniformly from that local range.
A scale of 1 uses the species' full mesh.

`peak_radius = 0` centers the biome at noon. For example, a pine belt with
`peak_radius = 1.5` and `half_width = 0.5` reaches its peak density and
peak size range at `1.5R`. At `1R` and `2R`, this Sun contributes half its
peak density and each size bound is halfway to its night value. Where
biomes overlap, their densities add and each Sun grows its own plants.

Vegetation grows on a regular `{5,4}` grid. Each tile is a geodesic pentagon
with five right angles, and four tiles meet at each corner. Each pentagon
covers `πR²/2`. Night roots are drawn uniformly by ground area. Fractional
counts are rounded probabilistically, so a night density of `0.1` gives a
tile outside all night-exclusion disks one baseline plant with probability
`0.1 × π/2 ≈ 16%`. For each Sun, the sampler allocates more draws to tile
sectors near its species' Gaussian ring and corrects for the exact density
at each root. Each species has separate seeded sequences for night and for
each Sun. [Vegetation sampler](src/world/ecology.rs)

`earth.grid.view_radius` sets the ground distance from the observer's feet to
the nearest point of a tile, in curvature radii. When a tile comes within
that distance, its plants, placed meshes and stars all load together. They
unload together when the entire tile is outside the radius. Walking within
one tile can bring another into range. Each tile has a stable address and seed,
so returning by a different route restores the same plants. [Pentagonal grid](src/world/ground_cells.rs)

To place a building, rock, or other finite mesh on Earth, pass its
`Object<Polygon>` to `world.tiles.place_on_ground` with a world-space pose, or
supply it in the ground objects passed to `World::new` at construction.
The object's origin projected onto Earth selects its tile. Its height,
orientation and material are preserved when the tile is loaded again. For
structures spanning many tiles, place sections in their respective tiles so
each section streams with the ground beneath it. [Ground objects](src/world/tiles.rs)

At each fragment, each Sun plane fills a disk of incoming directions. If the
perpendicular distance to the Sun is `d` and the curvature radius is `R`,
the disk's angular radius `a` satisfies `sin(a) = 1/cosh(d/R)`.
The shader integrates the incoming light over the part of this disk above
the receiving face's horizon. Thin grass blades also transmit some direct
light, so a backlit blade still shows its green color. Each Sun's
`disk_radiance` is the linear RGB emission of its visible disk, to which the
foreground air adds scattered light. Each Sun's independent `surface_radiance`
colors reflections and transmitted light.
Each Sun’s `ambient.color` adds diffuse fill above the shared `ambient.night`
floor. Each material scales the combined fill with its own `material.ambient`.
The weight of that fill is `clamp(response_factor × peak × sin²(a), 0, 1)^response_exponent`,
where `peak` is the largest channel of that Sun's surface radiance. The shader
sums all contributions in linear RGB. On an SDR display each channel saturates
independently at 1, so a disk with radiance `[100, 100, 60]` appears white.
The model omits cast shadows.

Each Earth pentagon generates its own stars. A star's foot is sampled uniformly
by area inside that pentagon. The perpendicular from the foot to the star
plane has a length sampled uniformly from `stars.gap`.
Moving toward the foot makes the apparent disk grow. The plane extends across
tile boundaries and keeps its emitted color, sampled uniformly between
`stars.colors.start` and `stars.colors.end` in linear RGB. Stars are purely
emissive. Sunlight affects their apparent color only through scattering in the
air along the sightline.

`stars.density` sets the mean count per `R²` everywhere on Earth. Each tile's
address and seed reproduce its stars on a return visit. Stars and vegetation
load and unload together with their tile. Each tile batches its stars in
the plane pass.
[Star field](src/world/stars.rs)

## Scattered daylight

The atmosphere occupies the first `0.45R` above Earth. For each sightline,
the shader adds the sunlight scattered from the air between the eye and the
first visible surface. The same calculation gives an empty sightline its sky
color. Surface and stellar radiance pass through the air at full strength.
This lets a night observer see daylit ground with blue light around it, while
a blade of grass close to the eye picks up very little haze.

The shader clips the ray to the air layer once. For each scattering Sun, it
integrates the full disk with the Rayleigh angular law over that segment.
The closed form also covers sky rays extending to the ideal horizon. Each
Sun's `scattering_radiance` is its effective RGB source in air, including the
air's color response. Set it to `[0, 0, 0]` to keep that Sun's surface lighting
while turning off its sky glow.
[Atmosphere shader](src/atmosphere.wgsl)

## Shapes and materials

`World::near` supplies the renderer with the global objects and the tiles
intersecting the viewer’s ground-distance disk. It locates the home pentagon
from the origin on each query, including after a teleport. Earth, the Suns,
the atmosphere and the horospheres belong to `World.global`. Each Sun supplies
its disk, illumination and vegetation rules. Suns can switch lighting detail
with distance, and each horosphere can limit its interior and fog to nearby
views. [Global objects](src/world/global.rs)

Scene objects share a visitor interface for drawing and contact queries. Groups
compose their local poses with the parent frame and can contain other groups.
A contact query first checks the tile bound or the height range of an entire
horosphere, then tests nearby trunk capsules or hexagonal facets. The renderer
batches tile geometry in its local frame. [Scene objects](src/world/scene.rs) ·
[Capsule contacts](src/physics/contact.rs)

Each `Object<S>` has a shape, a hyperbolic pose, and a material. Earth, Sun,
and stars use the `InfinitePlane` shape. Trees and grass use indexed Wgame
polygons. A nearby faceted horosphere with an enabled interior uses one Wgame
shader for both sides. All three shapes use the same material blend.
Transmission lights the backlit portion of a surface,
which still occludes objects behind it.
[Scene construction](src/world.rs)

Mesh vertices use object-local Poincaré half-space coordinates `(u, v, h)`,
with horizontal coordinates `u, v` and positive height `h`. The local origin
sits at `(0, 0, 1)`. Three indices define a face in the geodesic plane through
its vertices. One uploaded mesh can be drawn at many poses.

Each `[[horospheres]]` entry places a shell. Its `ground_offset` uses Fermi
coordinates, and its signed `distance` moves the local origin along the Earth
normal. The optional `rotation = [x, y, z]` gives right-handed angles in
degrees about successive local X, Y and Z axes. The default `[0, 0, 0]`
puts the ideal point overhead. The vault sits at `[-1.6, -0.9]`. The hall
starts at `[2.4, -1.4]` with rotation `[0, 90, -90]`, extending toward local
+X. The openings provide routes through the vault and hall.

`edge_length` is the geodesic distance between adjacent hexagon corners in
curvature radii. The corners lie on the local horosphere at chart height
`h=1`. Each optional part has its own settings.

- **Faces.** Set `faces.opening_period = N` for a missing face wherever both
  integer hexagon coordinates are multiples of `N` (at least 2). Zero or
  omission gives a continuous set of faces.
- **Edges.** Set `edges.width` to the full width of a band centered on each
  seam, measured along the facets in curvature radii. The band takes its own
  material, including around a missing face. An emission color makes the
  edges visible in darkness.

Each part accepts an `exterior` and an `interior` material. Omitting a side
makes the part transparent from that side. An explicitly empty material
(`exterior = {}`, for example) gives an opaque black surface. Omitting
`faces` gives an open edge lattice. Omitting `edges` leaves plain faces.
The sky Moon uses only exterior faces. The vault and hall have stone faces
and emissive seams with distinct inside and outside colors.

Set `interior_distance` in a `[[horospheres]]` entry to enable its interior
and fog. The cutoff measures approach to the
reference horoball, so the interior stays active however far you walk into
the hall. Beyond the cutoff, gaps in the exterior show the interior's mean
emission at the depth of the front facet. This reuses the fog source color
even when fog density is zero. Omit `interior_distance` for an exterior-only
object whose openings stay transparent at every distance.

Each shell has its own optional fog profile. The hall uses

```toml
[horospheres.fog]
density = 0.6
start_distance = 1.0
transition_width = 2.0
```

`start_distance` is the clear distance from the camera along each ray, measured
in curvature radii. Over the next `transition_width` radii the local extinction
rises from zero to `density` along a cubic smoothstep with zero slope at both
ends. With the settings above it is zero through `1R`, half strength at `2R`,
and full strength from `3R` onward. Both distances default to zero. A zero
transition width gives full density as soon as the clear distance ends.

Transmission is the exponential of the negative extinction integrated over the
part of the ray inside the shell. The distance profile follows the camera, so
a distant doorway can open directly onto full-density fog.
Scattering supplies the remaining fraction in the mean linear
emission color of the interior. Face interiors and seam bands are weighted by
their hyperbolic areas using the configured seam width. Openings contribute
zero face emission and keep their borders. Omit the block or set its density
to zero to disable fog for that shell.

The fog occupies the smooth horoball tangent to the centers of the facets.
Looking through a doorway accumulates fog only between entry and exit, up to
the first visible surface. The fog also scatters light in a world without Suns.
Solar scattering in the atmosphere has its own settings.
[Horosphere fog shader](src/fog.wgsl)

The exterior-only draw caches a finite hexagon mesh for each facet spacing.
A facet with chart center `c` and circumradius `r` faces an eye at `(u,v,h)`
only when `|c − (u,v)|² + h² < 1 + r²`. The limit at `h = 0` bounds all
possible exterior facets. Camera motion recenters the patch by whole cells
and updates the eye transform. The rasterizer supplies triangle depth.
This draw applies solar atmosphere to both solid surfaces and filled openings.

For exceptionally fine lattices whose patch radius exceeds 64 center spacings,
an analytic exterior shader writes depth to bound mesh memory. Within
`interior_distance`, one analytic draw handles both sides of a shell with
interior materials. A ray that passes through a doorway can hit the far wall.
The shader writes the depth of the nearest solid hit and integrates fog up to it.
[Exterior mesh](src/projection/horospheres/exterior.rs) · [Shell intersection shader](src/projection/horosphere.wgsl)

Wgame draws the atmospheric sky first. A depth-tested pass then draws complete
planes using a shared pair of triangles. The plane shader clips each pair to
its open Klein disk, giving the plane a continuous horizon as the viewer moves.
The mesh pass uses the same depth buffer, so the nearer surface is visible
where a mesh overlaps a plane.

## How the camera works

Mesh creation converts each local point once to a hyperboloid point
`(W, X, Y, Z)` and uploads its homogeneous representative
`(X/W, Y/W, Z/W, 1)`, keeping local vertex components bounded. Tile-bounded
objects such as stars and vegetation load and unload with their Earth tile.
Each loaded tile caches its instances and their object-to-tile poses. On
movement the host composes the inverse eye pose with each occupied tile's pose
in `f64`. The vertex shader applies the fixed object-to-tile pose followed by
the tile-to-eye pose in `f32`. Free objects, including Earth, the Suns and all
three horospheres, use their own camera-relative poses. The eye stays at the origin
of the rendering frame, looking along camera-local −Z. The eye pose maps that axis to the
walker's viewing direction and camera-local +Y to the top of the view.
[Tile rendering](src/projection/tiles.rs)

For a camera-relative point, `(X/W, Y/W, Z/W)` are its Klein coordinates.
Geodesic triangles are planar in this model. Passing `(X, Y, Z, W)` to
Wgame's perspective matrix lets the hardware clip triangles that cross the near
plane and rasterize each face directly. Wgame supplies the mesh shader hook,
instancing, depth buffer, and presentation.

The [host code](src/projection.rs) rescales both quaternions of a relative pose
by the same positive factor before upload. This keeps the shader coefficients
bounded and scales all four clip coordinates equally, preserving the image.
Nearby compact meshes retain local detail even when the camera and mesh share
a large world displacement. Distant meshes of fixed physical size occupy fewer
pixels, and depth values crowd together. For a long wall that reaches the
viewer, give sections their own local origins so nearby vertices also have a
nearby mesh origin.

## Checks

```sh
cargo test
WGPU_BACKEND=vulkan cargo test -- --ignored --test-threads=1 --nocapture
cargo run -- --config config.toml --smoke
```

GPU checks read back projected triangles, check occlusion between meshes and
planes, and exercise illumination independently of the demo layout.
CPU tests cover walking speed, horizon alignment, and jump
height and landing. The windowed smoke check exercises walking, looking,
jumping, reloading in flight, landing, resize, and presentation.

[Renderer benchmark and per-stage frame times](benchmarks/renderer.md)
