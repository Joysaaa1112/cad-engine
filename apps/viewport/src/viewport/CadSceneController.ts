import * as THREE from "three";
import { OrbitControls } from "three/examples/jsm/controls/OrbitControls.js";
import type {
  DecodedBodyMesh,
  SectionPlaneState,
  TopoKind,
} from "../protocol/types";
import {
  MAX_PICK_BODY_SLOT,
  type ViewPreset,
  samplePickWindow,
} from "./pickId";

/** World-space axis-aligned bounding box in CAD millimeters (`+Z` up). */
export interface ViewportBounds {
  min: [number, number, number];
  max: [number, number, number];
}

/** Resolved topological entity hit returned by GPU Color-ID picking. */
export interface PickedTopoEntity {
  bodyName: string;
  kind: TopoKind;
  index: number;
}

/** Maximum per-body selected face or edge IDs passed via shader uniforms. */
export const MAX_HIGHLIGHT_IDS = 32;

const PICK_RADIUS_PX = 3;
const PICK_WINDOW_SIZE = PICK_RADIUS_PX * 2 + 1;
const MIN_VIEW_DISTANCE = 5;
const DEFAULT_SCENE_RADIUS = 50;

/** Shared section plane uniforms included across visual and picking shaders. */
export const SECTION_UNIFORMS_GLSL = /* glsl */ `
uniform float uSectionEnabled;
uniform vec4 uSectionPlane;
`;

/**
 * Exact shared fragment `discard` predicate used by BOTH visual and GPU
 * Color-ID picking shaders so clipped-away geometry can never be picked.
 */
export const SECTION_DISCARD_GLSL = /* glsl */ `
if (uSectionEnabled > 0.5 && dot(vWorldPos, uSectionPlane.xyz) > uSectionPlane.w) {
  discard;
}
`;

const HIGHLIGHT_MATCH_GLSL = /* glsl */ `
uniform float uSelectedIds[32];
uniform float uSelectedCount;
uniform float uHoverId;

bool isIdHighlighted(float id, out bool isHovered, out bool isSelected) {
  isHovered = (uHoverId >= -0.5) && (abs(id - uHoverId) < 0.25);
  isSelected = false;
  for (int i = 0; i < 32; i++) {
    if (float(i) >= uSelectedCount) {
      break;
    }
    if (abs(id - uSelectedIds[i]) < 0.25) {
      isSelected = true;
      break;
    }
  }
  return isHovered || isSelected;
}
`;

const SOLID_VISUAL_VERTEX_SHADER = /* glsl */ `
attribute float aFaceId;
varying vec3 vWorldPos;
varying vec3 vWorldNormal;
varying vec3 vViewDir;
varying float vFaceId;

void main() {
  vec4 worldPos = modelMatrix * vec4(position, 1.0);
  vWorldPos = worldPos.xyz;
  vec3 rawNorm = mat3(modelMatrix) * normal;
  float normLen = length(rawNorm);
  vWorldNormal = normLen > 1e-6 ? rawNorm / normLen : vec3(0.0, 0.0, 1.0);
  vViewDir = cameraPosition - worldPos.xyz;
  vFaceId = aFaceId;
  gl_Position = projectionMatrix * viewMatrix * worldPos;
}
`;

/** Fragment shader for two-sided Blinn-Phong CAD steel faces and section cuts. */
export const SOLID_VISUAL_FRAGMENT_SHADER = /* glsl */ `
precision highp float;
${SECTION_UNIFORMS_GLSL}
${HIGHLIGHT_MATCH_GLSL}

varying vec3 vWorldPos;
varying vec3 vWorldNormal;
varying vec3 vViewDir;
varying float vFaceId;

void main() {
${SECTION_DISCARD_GLSL}
  float normLen = length(vWorldNormal);
  vec3 n = normLen > 1e-6 ? vWorldNormal / normLen : vec3(0.0, 0.0, 1.0);
  if (!gl_FrontFacing) {
    n = -n;
  }

  float viewLen = length(vViewDir);
  vec3 viewDir = viewLen > 1e-6 ? vViewDir / viewLen : vec3(0.0, 0.0, 1.0);

  vec3 keyDir = normalize(vec3(0.55, -0.65, 0.85));
  vec3 fillDir = normalize(vec3(-0.60, 0.50, 0.35));
  vec3 rimDir = normalize(vec3(0.0, 0.80, 0.50));

  float diffKey = max(dot(n, keyDir), 0.0);
  float diffFill = max(dot(n, fillDir), 0.0);
  float diffRim = max(dot(n, rimDir), 0.0);

  vec3 halfVec = normalize(keyDir + viewDir);
  float spec = pow(max(dot(n, halfVec), 0.0), 48.0) * 0.28;

  vec3 hemiSky = vec3(0.32, 0.36, 0.41);
  vec3 hemiGround = vec3(0.20, 0.22, 0.26);
  vec3 ambient = mix(hemiGround, hemiSky, 0.5 + 0.5 * n.z);

  // CAD steel front faces; warm coral (#e07a5f) on section interior backfaces.
  vec3 baseColor = (!gl_FrontFacing && uSectionEnabled > 0.5)
    ? vec3(0.878, 0.478, 0.373)
    : vec3(0.62, 0.67, 0.74);

  float faceId = floor(vFaceId + 0.5);
  bool isHovered = false;
  bool isSelected = false;
  isIdHighlighted(faceId, isHovered, isSelected);

  vec3 emissive = vec3(0.0);
  if (isSelected && isHovered) {
    vec3 mixed = mix(vec3(0.0, 0.898, 1.0), vec3(0.984, 0.749, 0.141), 0.35);
    baseColor = mix(baseColor, mixed, 0.60);
    emissive = mixed * 0.16;
  } else if (isSelected) {
    baseColor = mix(baseColor, vec3(0.0, 0.898, 1.0), 0.55);
    emissive = vec3(0.0, 0.898, 1.0) * 0.15;
  } else if (isHovered) {
    baseColor = mix(baseColor, vec3(0.984, 0.749, 0.141), 0.45);
    emissive = vec3(0.984, 0.749, 0.141) * 0.12;
  }

  vec3 lighting = ambient + vec3(0.74) * diffKey + vec3(0.26, 0.30, 0.36) * diffFill + vec3(0.16) * diffRim;
  vec3 color = baseColor * lighting + vec3(spec) + emissive;
  gl_FragColor = vec4(clamp(color, 0.0, 1.0), 1.0);
}
`;

function buildPickFragmentShader(
  varyingIdName: "vFaceId" | "vEdgeId",
  edgeBitOffset: "0.0" | "2.0",
): string {
  return /* glsl */ `
precision highp float;
${SECTION_UNIFORMS_GLSL}
uniform float uBodySlotPlusOne;

varying vec3 vWorldPos;
varying float ${varyingIdName};

void main() {
${SECTION_DISCARD_GLSL}
  float id = floor(${varyingIdName} + 0.5);
  if (uBodySlotPlusOne < 0.5 || id < 0.0 || id > 131071.5) {
    discard;
  }
  float bit16 = floor((id + 0.5) / 65536.0);
  float rem16 = id - bit16 * 65536.0;
  float byteG = floor((rem16 + 0.5) / 256.0);
  float byteB = rem16 - byteG * 256.0;
  float byteR = uBodySlotPlusOne * 4.0 + ${edgeBitOffset} + bit16;
  gl_FragColor = vec4(byteR / 255.0, byteG / 255.0, byteB / 255.0, 1.0);
}
`;
}

const SOLID_PICK_VERTEX_SHADER = /* glsl */ `
attribute float aFaceId;
varying vec3 vWorldPos;
varying float vFaceId;

void main() {
  vec4 worldPos = modelMatrix * vec4(position, 1.0);
  vWorldPos = worldPos.xyz;
  vFaceId = aFaceId;
  gl_Position = projectionMatrix * viewMatrix * worldPos;
}
`;

/** Fragment shader for GPU Color-ID picking of solid B-Rep faces. */
export const SOLID_PICK_FRAGMENT_SHADER = buildPickFragmentShader(
  "vFaceId",
  "0.0",
);

const EDGE_VERTEX_SHADER = /* glsl */ `
attribute float aEdgeId;
varying vec3 vWorldPos;
varying float vEdgeId;

void main() {
  vec4 worldPos = modelMatrix * vec4(position, 1.0);
  vWorldPos = worldPos.xyz;
  vEdgeId = aEdgeId;
  vec4 clipPos = projectionMatrix * viewMatrix * worldPos;
  clipPos.z -= 0.0005 * clipPos.w;
  gl_Position = clipPos;
}
`;

/** Fragment shader for B-Rep edge line segments (`#1e293b` / `#00e5ff` / `#fbbf24`). */
export const EDGE_VISUAL_FRAGMENT_SHADER = /* glsl */ `
precision highp float;
${SECTION_UNIFORMS_GLSL}
${HIGHLIGHT_MATCH_GLSL}

varying vec3 vWorldPos;
varying float vEdgeId;

void main() {
${SECTION_DISCARD_GLSL}
  float edgeId = floor(vEdgeId + 0.5);
  bool isHovered = false;
  bool isSelected = false;
  isIdHighlighted(edgeId, isHovered, isSelected);

  vec3 color = vec3(0.118, 0.161, 0.231); // #1e293b default
  if (isHovered) {
    color = vec3(0.984, 0.749, 0.141);    // #fbbf24 hover
  } else if (isSelected) {
    color = vec3(0.0, 0.898, 1.0);        // #00e5ff selected
  }
  gl_FragColor = vec4(color, 1.0);
}
`;

/** Fragment shader for GPU Color-ID picking of B-Rep edge segments. */
export const EDGE_PICK_FRAGMENT_SHADER = buildPickFragmentShader(
  "vEdgeId",
  "2.0",
);

/**
 * Computes the `vec4` plane uniform `(nx, ny, nz, offsetSign)` used in shaders:
 * fragments where `dot(worldPos, xyz) > w` are discarded when section cut is active.
 */
export function computeSectionPlaneUniform(
  section: SectionPlaneState,
): THREE.Vector4 {
  const sign = section.flipped ? -1 : 1;
  const w = sign * section.offset;
  switch (section.axis) {
    case "x":
      return new THREE.Vector4(sign, 0, 0, w);
    case "y":
      return new THREE.Vector4(0, sign, 0, w);
    case "z":
      return new THREE.Vector4(0, 0, sign, w);
  }
}

/**
 * Returns the unit vector pointing from camera target toward camera position for
 * standard CAD views in right-handed `+Z`-up coordinates.
 *
 * `Top` and `Bottom` include a tiny `-Y` offset (`1e-4`) so `camera.up = (0, 0, 1)`
 * avoids collinear lookAt singularity and frames `+X` to the right cleanly.
 */
export function getViewPresetDirection(
  preset: Exclude<ViewPreset, "Fit">,
): THREE.Vector3 {
  switch (preset) {
    case "Iso":
      return new THREE.Vector3(1, -1, 1).normalize();
    case "Front":
      return new THREE.Vector3(0, -1, 0);
    case "Back":
      return new THREE.Vector3(0, 1, 0);
    case "Right":
      return new THREE.Vector3(1, 0, 0);
    case "Left":
      return new THREE.Vector3(-1, 0, 0);
    case "Top":
      return new THREE.Vector3(0, -1e-4, 1).normalize();
    case "Bottom":
      return new THREE.Vector3(0, -1e-4, -1).normalize();
  }
}

/** Builds a Three.js `BufferGeometry` for a body's solid triangles (`position`, `normal`, `aFaceId`). */
export function buildSolidBufferGeometry(
  mesh: DecodedBodyMesh,
): THREE.BufferGeometry {
  const geometry = new THREE.BufferGeometry();
  geometry.setAttribute(
    "position",
    new THREE.Float32BufferAttribute(mesh.positions, 3),
  );
  geometry.setAttribute(
    "normal",
    new THREE.Float32BufferAttribute(mesh.normals, 3),
  );
  geometry.setAttribute(
    "aFaceId",
    new THREE.Float32BufferAttribute(new Float32Array(mesh.faceIds), 1),
  );
  geometry.setIndex(new THREE.Uint32BufferAttribute(mesh.indices, 1));
  if (mesh.vertexCount > 0) {
    geometry.computeBoundingBox();
    geometry.computeBoundingSphere();
  }
  return geometry;
}

/** Builds a Three.js `BufferGeometry` for a body's B-Rep edge polylines (`position`, `aEdgeId`). */
export function buildEdgeBufferGeometry(
  mesh: DecodedBodyMesh,
): THREE.BufferGeometry {
  const geometry = new THREE.BufferGeometry();
  geometry.setAttribute(
    "position",
    new THREE.Float32BufferAttribute(mesh.edgePositions, 3),
  );
  geometry.setAttribute(
    "aEdgeId",
    new THREE.Float32BufferAttribute(new Float32Array(mesh.edgeIds), 1),
  );
  if (mesh.edgeVertexCount > 0) {
    geometry.computeBoundingBox();
    geometry.computeBoundingSphere();
  }
  return geometry;
}

/** Computes the combined world-space AABB across all body vertex and edge buffers. */
export function computeMeshesBounds(
  meshes: Record<string, DecodedBodyMesh>,
): THREE.Box3 {
  const box = new THREE.Box3();
  const pt = new THREE.Vector3();

  for (const mesh of Object.values(meshes)) {
    const pos = mesh.positions;
    for (let i = 0; i + 2 < pos.length; i += 3) {
      pt.set(pos[i], pos[i + 1], pos[i + 2]);
      box.expandByPoint(pt);
    }
    const edgePos = mesh.edgePositions;
    for (let i = 0; i + 2 < edgePos.length; i += 3) {
      pt.set(edgePos[i], edgePos[i + 1], edgePos[i + 2]);
      box.expandByPoint(pt);
    }
  }

  return box;
}

function parseHighlightKey(
  rawKey: string,
): { bodyName: string; kind: "Face" | "Edge" | null; subIndex: number } | null {
  const lastColon = rawKey.lastIndexOf(":");
  if (lastColon <= 0 || lastColon === rawKey.length - 1) {
    return null;
  }
  const indexStr = rawKey.slice(lastColon + 1);
  const subIndex = Number(indexStr);
  if (!Number.isInteger(subIndex) || subIndex < 0) {
    return null;
  }

  const prefix = rawKey.slice(0, lastColon);
  if (prefix.endsWith(":Face")) {
    return {
      bodyName: prefix.slice(0, -":Face".length),
      kind: "Face",
      subIndex,
    };
  }
  if (prefix.endsWith(":Edge")) {
    return {
      bodyName: prefix.slice(0, -":Edge".length),
      kind: "Edge",
      subIndex,
    };
  }

  return { bodyName: prefix, kind: null, subIndex };
}

/**
 * Extracts up to `maxCount` unique face or edge indices belonging to `bodyName`
 * from a highlight key set (`"${bodyName}:${index}"`, `"${bodyName}:${kind}:${index}"`, or `"*:${index}"`).
 */
export function collectBodyHighlightIds(
  keys: Set<string>,
  bodyName: string,
  expectedKind: "Face" | "Edge",
  maxCount = MAX_HIGHLIGHT_IDS,
): number[] {
  const result: number[] = [];
  const seen = new Set<number>();

  for (const key of keys) {
    const parsed = parseHighlightKey(key);
    if (parsed === null) {
      continue;
    }
    if (parsed.bodyName !== bodyName && parsed.bodyName !== "*") {
      continue;
    }
    if (parsed.kind !== null && parsed.kind !== expectedKind) {
      continue;
    }
    if (seen.has(parsed.subIndex)) {
      continue;
    }
    seen.add(parsed.subIndex);
    result.push(parsed.subIndex);
    if (result.length >= maxCount) {
      break;
    }
  }

  return result;
}

/**
 * Resolves the hovered face and/or edge sub-index for `bodyName` from `hoverKey`.
 * Supports `"${bodyName}:Face:${index}"`, `"${bodyName}:Edge:${index}"`, and untagged `"${bodyName}:${index}"`.
 */
export function resolveBodyHoverIds(
  hoverKey: string | null,
  bodyName: string,
): { faceId: number; edgeId: number } {
  if (hoverKey === null) {
    return { faceId: -1, edgeId: -1 };
  }
  const parsed = parseHighlightKey(hoverKey);
  if (
    parsed === null ||
    (parsed.bodyName !== bodyName && parsed.bodyName !== "*")
  ) {
    return { faceId: -1, edgeId: -1 };
  }
  if (parsed.kind === "Face") {
    return { faceId: parsed.subIndex, edgeId: -1 };
  }
  if (parsed.kind === "Edge") {
    return { faceId: -1, edgeId: parsed.subIndex };
  }
  return { faceId: parsed.subIndex, edgeId: parsed.subIndex };
}

function boxToViewportBounds(box: THREE.Box3): ViewportBounds | null {
  if (box.isEmpty()) {
    return null;
  }
  return {
    min: [box.min.x, box.min.y, box.min.z],
    max: [box.max.x, box.max.y, box.max.z],
  };
}

interface HighlightUniforms {
  uSelectedIds: { value: Float32Array };
  uSelectedCount: { value: number };
  uHoverId: { value: number };
}

interface BodyRenderEntry {
  meshRef: DecodedBodyMesh;
  bodySlot: number;
  solidGeometry: THREE.BufferGeometry | null;
  edgeGeometry: THREE.BufferGeometry | null;
  visualSolidMesh: THREE.Mesh | null;
  pickSolidMesh: THREE.Mesh | null;
  visualEdgeLines: THREE.LineSegments | null;
  pickEdgeLines: THREE.LineSegments | null;
  visualSolidMaterial: THREE.ShaderMaterial | null;
  pickSolidMaterial: THREE.ShaderMaterial | null;
  visualEdgeMaterial: THREE.ShaderMaterial | null;
  pickEdgeMaterial: THREE.ShaderMaterial | null;
}

/**
 * Manages the Three.js `+Z`-up CAD scene, custom B-Rep shaders, synchronized
 * section plane clipping, and `7×7` edge-priority GPU Color-ID picking.
 */
export class CadSceneController {
  private readonly container: HTMLElement;
  private readonly renderer: THREE.WebGLRenderer;
  private readonly visualScene: THREE.Scene;
  private readonly pickScene: THREE.Scene;
  private readonly camera: THREE.PerspectiveCamera;
  private readonly controls: OrbitControls;
  private readonly pickRenderTarget: THREE.WebGLRenderTarget;
  private readonly pickPixelBuffer = new Uint8Array(
    PICK_WINDOW_SIZE * PICK_WINDOW_SIZE * 4,
  );
  private readonly gridHelper: THREE.GridHelper;
  private readonly axesHelper: THREE.AxesHelper;

  private readonly uSectionEnabled: { value: number } = { value: 0 };
  private readonly uSectionPlane: { value: THREE.Vector4 } = {
    value: new THREE.Vector4(0, 0, 1, 0),
  };

  private readonly bodyEntries = new Map<string, BodyRenderEntry>();
  private sortedBodyNames: string[] = [];
  private currentDocId: string | null = null;
  private hasFittedCurrentDoc = false;
  private sceneBounds = new THREE.Box3();
  private sceneRadius = DEFAULT_SCENE_RADIUS;

  private lastSelectedFaceKeys = new Set<string>();
  private lastSelectedEdgeKeys = new Set<string>();
  private lastHoverKey: string | null = null;

  private viewportWidth = 1;
  private viewportHeight = 1;
  private needsRender = true;
  private rafId: number | null = null;
  private disposed = false;

  constructor(container: HTMLElement) {
    this.container = container;
    this.viewportWidth = Math.max(1, Math.round(container.clientWidth || 1));
    this.viewportHeight = Math.max(1, Math.round(container.clientHeight || 1));

    this.renderer = new THREE.WebGLRenderer({
      antialias: true,
      powerPreference: "high-performance",
    });
    this.renderer.setPixelRatio(Math.min(window.devicePixelRatio || 1, 2));
    this.renderer.setSize(this.viewportWidth, this.viewportHeight, false);
    this.renderer.outputColorSpace = THREE.SRGBColorSpace;
    this.renderer.toneMapping = THREE.NoToneMapping;

    const domElement = this.renderer.domElement;
    domElement.style.width = "100%";
    domElement.style.height = "100%";
    domElement.style.display = "block";
    container.appendChild(domElement);

    this.visualScene = new THREE.Scene();
    this.visualScene.background = new THREE.Color(0xe6ecf2);

    this.pickScene = new THREE.Scene();

    // Rotate XY ground grid onto Z=0 plane in +Z-up CAD space.
    this.gridHelper = new THREE.GridHelper(200, 20, 0xcbd5e1, 0xd8e0ea);
    this.gridHelper.rotation.x = Math.PI / 2;
    this.gridHelper.position.z = -0.02;
    const gridMaterials = Array.isArray(this.gridHelper.material)
      ? this.gridHelper.material
      : [this.gridHelper.material];
    for (const mat of gridMaterials) {
      mat.transparent = true;
      mat.opacity = 0.55;
      mat.depthWrite = false;
    }
    this.visualScene.add(this.gridHelper);

    this.axesHelper = new THREE.AxesHelper(20);
    this.visualScene.add(this.axesHelper);

    this.camera = new THREE.PerspectiveCamera(
      40,
      this.viewportWidth / this.viewportHeight,
      0.1,
      20000,
    );
    // CRITICAL: set +Z up BEFORE constructing OrbitControls.
    this.camera.up.set(0, 0, 1);

    this.controls = new OrbitControls(this.camera, domElement);
    this.controls.enableDamping = true;
    this.controls.dampingFactor = 0.08;
    this.controls.screenSpacePanning = true;
    this.controls.addEventListener("change", this.handleControlsChange);

    this.pickRenderTarget = new THREE.WebGLRenderTarget(
      this.viewportWidth,
      this.viewportHeight,
      {
        minFilter: THREE.NearestFilter,
        magFilter: THREE.NearestFilter,
        format: THREE.RGBAFormat,
        type: THREE.UnsignedByteType,
        colorSpace: THREE.NoColorSpace,
        depthBuffer: true,
        stencilBuffer: false,
        samples: 0,
      },
    );

    this.applyViewPreset("Iso");
    this.renderVisual();
    this.startLoop();
  }

  private readonly handleControlsChange = (): void => {
    this.syncCameraClipPlanes();
    this.needsRender = true;
  };

  private startLoop(): void {
    const tick = () => {
      if (this.disposed) {
        return;
      }
      this.rafId = window.requestAnimationFrame(tick);
      const moved = this.controls.update();
      if (moved || this.needsRender) {
        this.renderVisual();
      }
    };
    this.rafId = window.requestAnimationFrame(tick);
  }

  private renderVisual(): void {
    if (this.disposed) {
      return;
    }
    this.needsRender = false;
    this.renderer.setRenderTarget(null);
    this.renderer.render(this.visualScene, this.camera);
  }

  private syncCameraClipPlanes(): void {
    const dist = Math.max(MIN_VIEW_DISTANCE, this.controls.getDistance());
    const desiredNear = Math.max(0.01, dist * 0.02);
    const desiredFar = Math.max(1000, dist * 25 + this.sceneRadius * 4);
    if (
      Math.abs(this.camera.near - desiredNear) / this.camera.near > 0.1 ||
      Math.abs(this.camera.far - desiredFar) / this.camera.far > 0.1
    ) {
      this.camera.near = desiredNear;
      this.camera.far = desiredFar;
      this.camera.updateProjectionMatrix();
    }
  }

  /**
   * Synchronizes Three.js meshes and B-Rep edge segments for `activeDocId`.
   * Reuses unchanged `DecodedBodyMesh` references and disposes stale GPU buffers.
   */
  syncMeshes(
    activeDocId: string | null,
    meshes: Record<string, DecodedBodyMesh>,
  ): ViewportBounds | null {
    if (this.disposed) {
      return null;
    }

    if (activeDocId !== this.currentDocId) {
      this.clearAllBodyEntries();
      this.currentDocId = activeDocId;
      this.hasFittedCurrentDoc = false;
    }

    const sortedNames = Object.keys(meshes).sort();
    const activeNameSet = new Set(sortedNames);

    for (const [existingName, entry] of this.bodyEntries.entries()) {
      if (!activeNameSet.has(existingName)) {
        this.disposeBodyEntry(entry);
        this.bodyEntries.delete(existingName);
      }
    }

    for (let slot = 0; slot < sortedNames.length; slot++) {
      const bodyName = sortedNames[slot];
      const nextMesh = meshes[bodyName];
      const existing = this.bodyEntries.get(bodyName);
      const slotUniformValue = slot <= MAX_PICK_BODY_SLOT ? slot + 1 : 0;

      if (existing !== undefined && existing.meshRef === nextMesh) {
        existing.bodySlot = slot;
        if (existing.pickSolidMaterial !== null) {
          existing.pickSolidMaterial.uniforms.uBodySlotPlusOne.value =
            slotUniformValue;
        }
        if (existing.pickEdgeMaterial !== null) {
          existing.pickEdgeMaterial.uniforms.uBodySlotPlusOne.value =
            slotUniformValue;
        }
        continue;
      }

      if (existing !== undefined) {
        this.disposeBodyEntry(existing);
        this.bodyEntries.delete(bodyName);
      }

      const created = this.createBodyEntry(nextMesh, slot, slotUniformValue);
      this.bodyEntries.set(bodyName, created);
    }

    this.sortedBodyNames = sortedNames;
    this.applyStoredHighlights();

    this.sceneBounds = computeMeshesBounds(meshes);
    if (!this.sceneBounds.isEmpty()) {
      const size = this.sceneBounds.getSize(new THREE.Vector3());
      this.sceneRadius = Math.max(1, size.length() * 0.5);
    } else {
      this.sceneRadius = DEFAULT_SCENE_RADIUS;
    }

    if (!this.hasFittedCurrentDoc && !this.sceneBounds.isEmpty()) {
      this.fitToBounds(this.sceneBounds);
      this.hasFittedCurrentDoc = true;
    }

    this.needsRender = true;
    return boxToViewportBounds(this.sceneBounds);
  }

  private createBodyEntry(
    mesh: DecodedBodyMesh,
    bodySlot: number,
    slotUniformValue: number,
  ): BodyRenderEntry {
    let solidGeometry: THREE.BufferGeometry | null = null;
    let visualSolidMesh: THREE.Mesh | null = null;
    let pickSolidMesh: THREE.Mesh | null = null;
    let visualSolidMaterial: THREE.ShaderMaterial | null = null;
    let pickSolidMaterial: THREE.ShaderMaterial | null = null;

    if (mesh.vertexCount > 0 && mesh.indexCount > 0) {
      solidGeometry = buildSolidBufferGeometry(mesh);
      visualSolidMaterial = new THREE.ShaderMaterial({
        vertexShader: SOLID_VISUAL_VERTEX_SHADER,
        fragmentShader: SOLID_VISUAL_FRAGMENT_SHADER,
        side: THREE.DoubleSide,
        polygonOffset: true,
        polygonOffsetFactor: 1,
        polygonOffsetUnits: 1,
        uniforms: {
          uSectionEnabled: this.uSectionEnabled,
          uSectionPlane: this.uSectionPlane,
          uSelectedIds: { value: new Float32Array(MAX_HIGHLIGHT_IDS) },
          uSelectedCount: { value: 0 },
          uHoverId: { value: -1 },
        },
      });
      pickSolidMaterial = new THREE.ShaderMaterial({
        vertexShader: SOLID_PICK_VERTEX_SHADER,
        fragmentShader: SOLID_PICK_FRAGMENT_SHADER,
        side: THREE.DoubleSide,
        polygonOffset: true,
        polygonOffsetFactor: 1,
        polygonOffsetUnits: 1,
        uniforms: {
          uSectionEnabled: this.uSectionEnabled,
          uSectionPlane: this.uSectionPlane,
          uBodySlotPlusOne: { value: slotUniformValue },
        },
      });
      visualSolidMesh = new THREE.Mesh(solidGeometry, visualSolidMaterial);
      pickSolidMesh = new THREE.Mesh(solidGeometry, pickSolidMaterial);
      this.visualScene.add(visualSolidMesh);
      this.pickScene.add(pickSolidMesh);
    }

    let edgeGeometry: THREE.BufferGeometry | null = null;
    let visualEdgeLines: THREE.LineSegments | null = null;
    let pickEdgeLines: THREE.LineSegments | null = null;
    let visualEdgeMaterial: THREE.ShaderMaterial | null = null;
    let pickEdgeMaterial: THREE.ShaderMaterial | null = null;

    if (mesh.edgeVertexCount > 0) {
      edgeGeometry = buildEdgeBufferGeometry(mesh);
      visualEdgeMaterial = new THREE.ShaderMaterial({
        vertexShader: EDGE_VERTEX_SHADER,
        fragmentShader: EDGE_VISUAL_FRAGMENT_SHADER,
        uniforms: {
          uSectionEnabled: this.uSectionEnabled,
          uSectionPlane: this.uSectionPlane,
          uSelectedIds: { value: new Float32Array(MAX_HIGHLIGHT_IDS) },
          uSelectedCount: { value: 0 },
          uHoverId: { value: -1 },
        },
      });
      pickEdgeMaterial = new THREE.ShaderMaterial({
        vertexShader: EDGE_VERTEX_SHADER,
        fragmentShader: EDGE_PICK_FRAGMENT_SHADER,
        uniforms: {
          uSectionEnabled: this.uSectionEnabled,
          uSectionPlane: this.uSectionPlane,
          uBodySlotPlusOne: { value: slotUniformValue },
        },
      });
      visualEdgeLines = new THREE.LineSegments(
        edgeGeometry,
        visualEdgeMaterial,
      );
      pickEdgeLines = new THREE.LineSegments(edgeGeometry, pickEdgeMaterial);
      this.visualScene.add(visualEdgeLines);
      this.pickScene.add(pickEdgeLines);
    }

    return {
      meshRef: mesh,
      bodySlot,
      solidGeometry,
      edgeGeometry,
      visualSolidMesh,
      pickSolidMesh,
      visualEdgeLines,
      pickEdgeLines,
      visualSolidMaterial,
      pickSolidMaterial,
      visualEdgeMaterial,
      pickEdgeMaterial,
    };
  }

  private clearAllBodyEntries(): void {
    for (const entry of this.bodyEntries.values()) {
      this.disposeBodyEntry(entry);
    }
    this.bodyEntries.clear();
    this.sortedBodyNames = [];
  }

  private disposeBodyEntry(entry: BodyRenderEntry): void {
    if (entry.visualSolidMesh !== null) {
      this.visualScene.remove(entry.visualSolidMesh);
    }
    if (entry.pickSolidMesh !== null) {
      this.pickScene.remove(entry.pickSolidMesh);
    }
    if (entry.visualEdgeLines !== null) {
      this.visualScene.remove(entry.visualEdgeLines);
    }
    if (entry.pickEdgeLines !== null) {
      this.pickScene.remove(entry.pickEdgeLines);
    }
    entry.solidGeometry?.dispose();
    entry.edgeGeometry?.dispose();
    entry.visualSolidMaterial?.dispose();
    entry.pickSolidMaterial?.dispose();
    entry.visualEdgeMaterial?.dispose();
    entry.pickEdgeMaterial?.dispose();
  }

  /**
   * Updates per-body shader highlight uniforms for selected faces, selected
   * B-Rep edges, and the currently hovered face or edge without re-uploading buffers.
   */
  setHighlights(
    selectedFaceKeys: Set<string>,
    selectedEdgeKeys: Set<string>,
    hoverKey: string | null,
  ): void {
    this.lastSelectedFaceKeys = selectedFaceKeys;
    this.lastSelectedEdgeKeys = selectedEdgeKeys;
    this.lastHoverKey = hoverKey;
    this.applyStoredHighlights();
    this.needsRender = true;
  }

  private applyStoredHighlights(): void {
    for (const [bodyName, entry] of this.bodyEntries.entries()) {
      const hover = resolveBodyHoverIds(this.lastHoverKey, bodyName);

      if (entry.visualSolidMaterial !== null) {
        const faceIds = collectBodyHighlightIds(
          this.lastSelectedFaceKeys,
          bodyName,
          "Face",
        );
        this.writeHighlightUniforms(
          entry.visualSolidMaterial.uniforms as unknown as HighlightUniforms,
          faceIds,
          hover.faceId,
        );
      }

      if (entry.visualEdgeMaterial !== null) {
        const edgeIds = collectBodyHighlightIds(
          this.lastSelectedEdgeKeys,
          bodyName,
          "Edge",
        );
        this.writeHighlightUniforms(
          entry.visualEdgeMaterial.uniforms as unknown as HighlightUniforms,
          edgeIds,
          hover.edgeId,
        );
      }
    }
  }

  private writeHighlightUniforms(
    uniforms: HighlightUniforms,
    ids: number[],
    hoverId: number,
  ): void {
    const arr = uniforms.uSelectedIds.value;
    const count = Math.min(ids.length, MAX_HIGHLIGHT_IDS);
    for (let i = 0; i < count; i++) {
      arr[i] = ids[i];
    }
    uniforms.uSelectedCount.value = count;
    uniforms.uHoverId.value = hoverId;
  }

  /**
   * Synchronizes the active section plane clipping state across BOTH visual
   * and GPU Color-ID picking shaders.
   */
  setSectionPlane(
    section: SectionPlaneState,
    boundsBox?: THREE.Box3,
  ): ViewportBounds | null {
    this.uSectionEnabled.value = section.enabled ? 1 : 0;
    this.uSectionPlane.value.copy(computeSectionPlaneUniform(section));
    this.needsRender = true;
    return boxToViewportBounds(boundsBox ?? this.sceneBounds);
  }

  /** Applies a standard `+Z`-up CAD camera preset or fits the current bounds. */
  applyViewPreset(preset: ViewPreset): void {
    if (this.disposed) {
      return;
    }
    if (preset === "Fit") {
      this.fitToBounds();
      return;
    }
    const dir = getViewPresetDirection(preset);
    this.frameBoundsFromDirection(
      this.sceneBounds.isEmpty() ? null : this.sceneBounds,
      dir,
    );
  }

  /** Frames `boundsBox` (or current scene bounds) preserving the current viewing direction. */
  fitToBounds(boundsBox?: THREE.Box3): void {
    if (this.disposed) {
      return;
    }
    const dir = this.camera.position.clone().sub(this.controls.target);
    if (dir.lengthSq() < 1e-8) {
      dir.copy(getViewPresetDirection("Iso"));
    } else {
      dir.normalize();
    }
    const targetBounds =
      boundsBox ?? (this.sceneBounds.isEmpty() ? null : this.sceneBounds);
    this.frameBoundsFromDirection(targetBounds, dir);
  }

  private frameBoundsFromDirection(
    boundsBox: THREE.Box3 | null,
    viewDirection: THREE.Vector3,
  ): void {
    const center = new THREE.Vector3(0, 0, 0);
    let radius = DEFAULT_SCENE_RADIUS;

    if (boundsBox !== null && !boundsBox.isEmpty()) {
      boundsBox.getCenter(center);
      const size = boundsBox.getSize(new THREE.Vector3());
      radius = Math.max(1, size.length() * 0.5);
    }

    const vFov = THREE.MathUtils.degToRad(this.camera.fov);
    const aspect = Math.max(0.1, this.camera.aspect);
    const hFov = 2 * Math.atan(Math.tan(vFov * 0.5) * aspect);
    const minHalfFov = Math.max(0.05, Math.min(vFov, hFov) * 0.5);
    const distance = Math.max(
      MIN_VIEW_DISTANCE,
      (radius / Math.sin(minHalfFov)) * 1.15,
    );

    const prevDamping = this.controls.enableDamping;
    this.controls.enableDamping = false;
    // Flush any pending orbit inertia before snapping camera to exact preset/bounds.
    this.controls.update();

    this.controls.target.copy(center);
    this.camera.up.set(0, 0, 1);
    this.camera.position.copy(center).addScaledVector(viewDirection, distance);
    this.camera.near = Math.max(0.01, distance * 0.02);
    this.camera.far = Math.max(1000, distance * 25 + radius * 4);
    this.camera.updateProjectionMatrix();

    this.controls.update();
    this.controls.enableDamping = prevDamping;

    this.needsRender = true;
  }

  /**
   * Renders a scissored `7×7` CSS-pixel region into the `NoColorSpace` picking
   * render target and applies `samplePickWindow` edge-priority decoding.
   */
  pickAtClientPoint(
    clientX: number,
    clientY: number,
  ): PickedTopoEntity | null {
    if (this.disposed || this.sortedBodyNames.length === 0) {
      return null;
    }

    const rect = this.renderer.domElement.getBoundingClientRect();
    if (rect.width <= 0 || rect.height <= 0) {
      return null;
    }

    const cssX = clientX - rect.left;
    const cssY = clientY - rect.top;
    if (cssX < 0 || cssX >= rect.width || cssY < 0 || cssY >= rect.height) {
      return null;
    }

    const rtWidth = Math.max(1, Math.round(rect.width));
    const rtHeight = Math.max(1, Math.round(rect.height));
    if (
      this.pickRenderTarget.width !== rtWidth ||
      this.pickRenderTarget.height !== rtHeight
    ) {
      this.pickRenderTarget.setSize(rtWidth, rtHeight);
    }

    const px = Math.min(rtWidth - 1, Math.max(0, Math.floor(cssX)));
    const pyTop = Math.min(rtHeight - 1, Math.max(0, Math.floor(cssY)));
    // Convert top-down DOM Y coordinate to WebGL bottom-up render-target Y.
    const rtX = px;
    const rtY = rtHeight - 1 - pyTop;

    const minX = Math.max(0, rtX - PICK_RADIUS_PX);
    const maxX = Math.min(rtWidth - 1, rtX + PICK_RADIUS_PX);
    const minY = Math.max(0, rtY - PICK_RADIUS_PX);
    const maxY = Math.min(rtHeight - 1, rtY + PICK_RADIUS_PX);
    const readW = maxX - minX + 1;
    const readH = maxY - minY + 1;

    this.pickRenderTarget.viewport.set(0, 0, rtWidth, rtHeight);
    this.pickRenderTarget.scissor.set(minX, minY, readW, readH);
    this.pickRenderTarget.scissorTest = true;

    const prevClearColor = this.renderer.getClearColor(new THREE.Color());
    const prevClearAlpha = this.renderer.getClearAlpha();

    try {
      this.renderer.setRenderTarget(this.pickRenderTarget);
      this.renderer.setClearColor(0x000000, 0);
      this.renderer.render(this.pickScene, this.camera);
      this.renderer.readRenderTargetPixels(
        this.pickRenderTarget,
        minX,
        minY,
        readW,
        readH,
        this.pickPixelBuffer,
      );
    } finally {
      this.renderer.setClearColor(prevClearColor, prevClearAlpha);
      this.renderer.setRenderTarget(null);
    }

    const hit = samplePickWindow(
      this.pickPixelBuffer,
      readW,
      readH,
      rtX - minX,
      rtY - minY,
      PICK_RADIUS_PX,
    );
    if (hit === null) {
      return null;
    }

    const bodyName = this.sortedBodyNames[hit.bodySlot];
    if (bodyName === undefined) {
      return null;
    }

    return {
      bodyName,
      kind: hit.kind,
      index: hit.subIndex,
    };
  }

  /** Resizes renderer, camera aspect ratio, and picking render target cleanly. */
  resize(width: number, height: number): void {
    if (this.disposed) {
      return;
    }
    const safeWidth = Math.max(1, Math.round(width));
    const safeHeight = Math.max(1, Math.round(height));
    if (
      safeWidth === this.viewportWidth &&
      safeHeight === this.viewportHeight
    ) {
      return;
    }

    this.viewportWidth = safeWidth;
    this.viewportHeight = safeHeight;

    this.renderer.setPixelRatio(Math.min(window.devicePixelRatio || 1, 2));
    this.renderer.setSize(safeWidth, safeHeight, false);
    this.pickRenderTarget.setSize(safeWidth, safeHeight);

    this.camera.aspect = safeWidth / safeHeight;
    this.camera.updateProjectionMatrix();
    this.needsRender = true;
  }

  /** Stops the animation loop and disposes all GPU geometries, materials, and contexts. */
  dispose(): void {
    if (this.disposed) {
      return;
    }
    this.disposed = true;

    if (this.rafId !== null) {
      window.cancelAnimationFrame(this.rafId);
      this.rafId = null;
    }

    this.controls.removeEventListener("change", this.handleControlsChange);
    this.controls.dispose();

    this.clearAllBodyEntries();

    this.disposeHelperObject(this.gridHelper);
    this.disposeHelperObject(this.axesHelper);

    this.pickRenderTarget.dispose();
    this.renderer.dispose();

    const domElement = this.renderer.domElement;
    if (domElement.parentNode === this.container) {
      this.container.removeChild(domElement);
    }
  }

  private disposeHelperObject(obj: THREE.LineSegments): void {
    this.visualScene.remove(obj);
    obj.geometry.dispose();
    const materials = Array.isArray(obj.material) ? obj.material : [obj.material];
    for (const mat of materials) {
      mat.dispose();
    }
  }
}
