<template>
  <div ref="sceneContainer" class="scene-container"></div>
</template>

<script setup>
import { onMounted, onUnmounted, ref } from 'vue'
import * as THREE from 'three'
import { OrbitControls } from 'three/examples/jsm/controls/OrbitControls.js'
import { GLTFLoader } from 'three/examples/jsm/loaders/GLTFLoader.js'
import TWEEN from '@tweenjs/tween.js'

const DEFAULT_AZIMUTH = -22
const DEFAULT_POLAR_ANGLE = 60
const DEFAULT_FOV = 45
const DEFAULT_NEAR = 0.2
const DEFAULT_FAR = 500
const MIN_DISTANCE = 10
const MAX_DISTANCE = 80
const MIN_FOV = 20
const MAX_FOV = 80
const MIN_NEAR = 0.01
const MIN_FAR_GAP = 0.01
const MIN_POLAR_GAP = 0.5
const WORLD_ORIGIN = new THREE.Vector3(2, 2, 0)

const emit = defineEmits(['scene-state'])
const sceneContainer = ref(null)
const sectionPlane = new THREE.Plane(new THREE.Vector3(0, 0, -1), 0)
const sectionPlanes = [sectionPlane]
const site = {
  modelCenter: new THREE.Vector3(),
  size: new THREE.Vector3(),
  ready: false
}
const sceneMeshes = []
const defaultSectionMeshIds = new Set()
const sectionMeshIds = new Set()
const originalMaterialSettings = new WeakMap()
let meshStateCache = []
const orbitLimits = {
  minDistance: MIN_DISTANCE,
  maxDistance: MAX_DISTANCE,
  minPolarAngle: 0,
  maxPolarAngle: Math.PI
}

let scene, camera, renderer, controls, animationFrameId
let resizeObserver
let sectionMode = 'follow-camera'
let sectionRatio = 50
let fixedSectionPlane = null
let lastEmitTime = 0
let lastEmitted = ''
let meshStateDirty = true

onMounted(() => {
  initThree()
  resizeObserver = new ResizeObserver(onContainerResize)
  resizeObserver.observe(sceneContainer.value)
  loadModel()
  animate()
})

onUnmounted(() => {
  cancelAnimationFrame(animationFrameId)
  resizeObserver?.disconnect()
  if (renderer) {
    renderer.domElement.removeEventListener('wheel', onWheel)
    renderer.dispose()
  }
  TWEEN.removeAll()
})

const initThree = () => {
  scene = new THREE.Scene()
  scene.background = new THREE.Color(0x14161a)

  const width = sceneContainer.value.clientWidth
  const height = sceneContainer.value.clientHeight
  camera = new THREE.PerspectiveCamera(
    DEFAULT_FOV,
    width / height,
    DEFAULT_NEAR,
    DEFAULT_FAR
  )

  renderer = new THREE.WebGLRenderer({ antialias: true })
  renderer.setPixelRatio(window.devicePixelRatio)
  renderer.setSize(width, height)
  renderer.localClippingEnabled = true
  renderer.domElement.addEventListener('wheel', onWheel, { passive: false })
  sceneContainer.value.appendChild(renderer.domElement)

  controls = new OrbitControls(camera, renderer.domElement)
  controls.enableDamping = true
  controls.dampingFactor = 0.06
  controls.enableRotate = true
  controls.enableZoom = false
  controls.enablePan = true
  controls.screenSpacePanning = false
  controls.panSpeed = 0.6
  controls.minDistance = orbitLimits.minDistance
  controls.maxDistance = orbitLimits.maxDistance
  controls.minPolarAngle = orbitLimits.minPolarAngle
  controls.maxPolarAngle = orbitLimits.maxPolarAngle
  controls.mouseButtons = {
    LEFT: THREE.MOUSE.ROTATE,
    MIDDLE: THREE.MOUSE.DOLLY,
    RIGHT: THREE.MOUSE.PAN
  }

  scene.add(new THREE.AmbientLight(0xffffff, 0.6))
  scene.add(new THREE.HemisphereLight(0xffffff, 0x2a2f36, 1.2))

  const sun = new THREE.DirectionalLight(0xffffff, 1.5)
  sun.position.set(18, 30, 14)
  scene.add(sun)

  const fill = new THREE.DirectionalLight(0xffffff, 0.5)
  fill.position.set(-16, 12, -18)
  scene.add(fill)
}

const loadModel = () => {
  const loader = new GLTFLoader()
  loader.load(
    '/model.glb',
    (gltf) => {
      const model = gltf.scene
      scene.add(model)
      fitScene(model)
      enableSection(model)
      resetView(false)
    },
    undefined,
    () => {
      console.warn('未检测到 /public/model.glb，使用 Mock 演示模型。')
      const mock = createMockScene()
      scene.add(mock)
      fitScene(mock)
      enableSection(mock)
      resetView(false)
    }
  )
}

const isShellMesh = (mesh) =>
  mesh.name.startsWith('JYJLJ') && !mesh.name.startsWith('JYJLJ_SB')

const applyMeshClipping = (mesh, enabled) => {
  const materials = Array.isArray(mesh.material) ? mesh.material : [mesh.material]
  materials.forEach((material) => {
    if (!originalMaterialSettings.has(material)) {
      originalMaterialSettings.set(material, {
        clippingPlanes: material.clippingPlanes,
        clipShadows: material.clipShadows,
        side: material.side
      })
    }
    const original = originalMaterialSettings.get(material)
    material.clippingPlanes = enabled ? sectionPlanes : original.clippingPlanes
    material.clipShadows = enabled ? true : original.clipShadows
    material.side = enabled ? THREE.DoubleSide : original.side
    material.needsUpdate = true
  })
}

const enableSection = (model) => {
  const nameCounts = new Map()
  let meshIndex = 0

  model.traverse((child) => {
    if (!child.isMesh) return

    meshIndex += 1
    child.material = Array.isArray(child.material)
      ? child.material.map((material) => material.clone())
      : child.material.clone()
    const height = new THREE.Box3().setFromObject(child).getSize(new THREE.Vector3()).y
    const defaultEnabled = isShellMesh(child) && height >= 0.3
    const baseName = child.name.trim() || `Mesh ${meshIndex}`
    const count = (nameCounts.get(baseName) || 0) + 1
    nameCounts.set(baseName, count)
    const label = count === 1 ? baseName : `${baseName} (${count})`

    sceneMeshes.push({ id: child.uuid, label, mesh: child })
    if (defaultEnabled) defaultSectionMeshIds.add(child.uuid)
  })

  sectionMeshIds.clear()
  defaultSectionMeshIds.forEach((id) => sectionMeshIds.add(id))
  sceneMeshes.forEach(({ id, mesh }) => applyMeshClipping(mesh, sectionMeshIds.has(id)))
  refreshMeshState()
}

const createMockScene = () => {
  const group = new THREE.Group()
  const shell = new THREE.Mesh(
    new THREE.BoxGeometry(30, 7.3, 20),
    new THREE.MeshStandardMaterial({ color: 0x9aa4b2, roughness: 0.8, metalness: 0.05 })
  )
  shell.name = 'JYJLJ_1'
  group.add(shell)

  const colors = [0xff5722, 0x2196f3, 0xffeb3b, 0x9c27b0, 0x009688]
  for (let i = 0; i < 12; i++) {
    const device = new THREE.Mesh(
      new THREE.CylinderGeometry(0.5, 0.5, 1.6, 16),
      new THREE.MeshStandardMaterial({
        color: colors[i % colors.length],
        roughness: 0.4,
        metalness: 0.6
      })
    )
    device.name = `JYJLJ_SB_${String(i + 1).padStart(2, '0')}`
    device.position.set((Math.random() - 0.5) * 22, -1.6, (Math.random() - 0.5) * 14)
    group.add(device)
  }

  return group
}

const fitScene = (object) => {
  const box = new THREE.Box3().setFromObject(object)
  box.getSize(site.size)
  box.getCenter(site.modelCenter)
  site.ready = true

  controls.target.copy(WORLD_ORIGIN)
}

const fitDistance = (fov = DEFAULT_FOV) => {
  const halfDiagonal = Math.hypot(site.size.x, site.size.z) / 2
  const verticalFov = THREE.MathUtils.degToRad(fov)
  const horizontalFov = 2 * Math.atan(Math.tan(verticalFov / 2) * camera.aspect)
  return THREE.MathUtils.clamp(
    (halfDiagonal / Math.tan(horizontalFov / 2)) * 1.08,
    MIN_DISTANCE,
    MAX_DISTANCE
  )
}

const setCameraOrbit = ({ theta, phi, radius }) => {
  const spherical = new THREE.Spherical(
    THREE.MathUtils.clamp(radius, orbitLimits.minDistance, orbitLimits.maxDistance),
    THREE.MathUtils.clamp(
      THREE.MathUtils.degToRad(phi),
      orbitLimits.minPolarAngle,
      orbitLimits.maxPolarAngle
    ),
    THREE.MathUtils.degToRad(theta)
  )
  camera.position.copy(controls.target).add(new THREE.Vector3().setFromSpherical(spherical))
  controls.update()
}

const readOrbit = () => {
  const spherical = new THREE.Spherical().setFromVector3(
    camera.position.clone().sub(controls.target)
  )
  return {
    theta: +THREE.MathUtils.radToDeg(spherical.theta).toFixed(1),
    phi: +THREE.MathUtils.radToDeg(spherical.phi).toFixed(1),
    radius: +spherical.radius.toFixed(2)
  }
}

const resetView = (animated = true) => {
  if (!site.ready) return
  TWEEN.removeAll()
  const destinationTarget = WORLD_ORIGIN.clone()
  orbitLimits.minDistance = MIN_DISTANCE
  orbitLimits.maxDistance = MAX_DISTANCE
  orbitLimits.minPolarAngle = 0
  orbitLimits.maxPolarAngle = Math.PI
  controls.minDistance = orbitLimits.minDistance
  controls.maxDistance = orbitLimits.maxDistance
  controls.minPolarAngle = orbitLimits.minPolarAngle
  controls.maxPolarAngle = orbitLimits.maxPolarAngle
  camera.fov = DEFAULT_FOV
  camera.near = DEFAULT_NEAR
  camera.far = DEFAULT_FAR
  camera.updateProjectionMatrix()
  sectionRatio = 50
  sectionMode = 'follow-camera'
  fixedSectionPlane = null
  sectionMeshIds.clear()
  defaultSectionMeshIds.forEach((id) => sectionMeshIds.add(id))
  sceneMeshes.forEach(({ id, mesh }) => applyMeshClipping(mesh, sectionMeshIds.has(id)))
  refreshMeshState()

  const distance = fitDistance()
  const destinationPosition = destinationTarget
    .clone()
    .add(
      new THREE.Vector3().setFromSpherical(
        new THREE.Spherical(
          distance,
          THREE.MathUtils.degToRad(DEFAULT_POLAR_ANGLE),
          THREE.MathUtils.degToRad(DEFAULT_AZIMUTH)
        )
      )
    )
  const from = {
    position: camera.position.clone(),
    target: controls.target.clone(),
    fov: camera.fov,
    near: camera.near,
    far: camera.far,
    sectionRatio
  }
  const applyProgress = (progress) => {
    camera.position.lerpVectors(from.position, destinationPosition, progress)
    controls.target.lerpVectors(from.target, destinationTarget, progress)
    camera.fov = THREE.MathUtils.lerp(from.fov, DEFAULT_FOV, progress)
    camera.near = THREE.MathUtils.lerp(from.near, DEFAULT_NEAR, progress)
    camera.far = THREE.MathUtils.lerp(from.far, DEFAULT_FAR, progress)
    sectionRatio = THREE.MathUtils.lerp(from.sectionRatio, 50, progress)
    camera.updateProjectionMatrix()
    controls.update()
    updateSectionPlane()
    emitSceneState()
  }

  if (animated) {
    const state = { progress: 0 }
    new TWEEN.Tween(state, TWEEN)
      .to({ progress: 1 }, 700)
      .easing(TWEEN.Easing.Cubic.InOut)
      .onUpdate(() => applyProgress(state.progress))
      .start()
  } else {
    applyProgress(1)
  }
}

const setOrbitLimits = (limits) => {
  const minDistance = Math.max(0.1, Number(limits.minDistance) || 0.1)
  orbitLimits.minDistance = minDistance
  orbitLimits.maxDistance = Math.max(minDistance + 0.1, Number(limits.maxDistance) || minDistance + 0.1)

  const minPolarAngle = THREE.MathUtils.clamp(
    THREE.MathUtils.degToRad(Number(limits.minPolarAngle) || 0),
    0,
    Math.PI - THREE.MathUtils.degToRad(MIN_POLAR_GAP)
  )
  orbitLimits.minPolarAngle = minPolarAngle
  orbitLimits.maxPolarAngle = Math.max(
    minPolarAngle + THREE.MathUtils.degToRad(MIN_POLAR_GAP),
    THREE.MathUtils.clamp(
      THREE.MathUtils.degToRad(Number(limits.maxPolarAngle) || 180),
      0,
      Math.PI
    )
  )
  orbitLimits.maxPolarAngle = Math.min(orbitLimits.maxPolarAngle, Math.PI)

  controls.minDistance = orbitLimits.minDistance
  controls.maxDistance = orbitLimits.maxDistance
  controls.minPolarAngle = orbitLimits.minPolarAngle
  controls.maxPolarAngle = orbitLimits.maxPolarAngle
}

const setSceneParams = (partial) => {
  TWEEN.removeAll()

  if (partial.orbitLimits) setOrbitLimits(partial.orbitLimits)
  if (partial.target) {
    controls.target.set(partial.target.x, partial.target.y, partial.target.z)
  }
  if (partial.position) {
    camera.position.set(partial.position.x, partial.position.y, partial.position.z)
  }
  if (partial.orbit) setCameraOrbit(partial.orbit)

  if (partial.fov !== undefined) {
    camera.fov = THREE.MathUtils.clamp(Number(partial.fov), MIN_FOV, MAX_FOV)
  }
  if (partial.near !== undefined || partial.far !== undefined) {
    const near = Math.max(MIN_NEAR, Number(partial.near ?? camera.near))
    const far = Math.max(near + MIN_FAR_GAP, Number(partial.far ?? camera.far))
    camera.near = near
    camera.far = far
  }
  camera.updateProjectionMatrix()

  if (partial.sectionMode && partial.sectionMode !== sectionMode) {
    if (partial.sectionMode === 'fixed') {
      updateSectionPlane()
      fixedSectionPlane = sectionPlane.clone()
    } else {
      fixedSectionPlane = null
    }
    sectionMode = partial.sectionMode
  }
  if (partial.sectionRatio !== undefined) {
    sectionRatio = THREE.MathUtils.clamp(Number(partial.sectionRatio), 0, 100)
  }
  if (partial.participatingMeshIds) {
    const selectedIds = new Set(partial.participatingMeshIds)
    sectionMeshIds.clear()
    selectedIds.forEach((id) => {
      if (sceneMeshes.some((entry) => entry.id === id)) sectionMeshIds.add(id)
    })
    sceneMeshes.forEach(({ id, mesh }) => applyMeshClipping(mesh, sectionMeshIds.has(id)))
    refreshMeshState()
  }

  controls.update()
  updateSectionPlane()
  emitSceneState()
}

const onWheel = (event) => {
  event.preventDefault()
  const orbit = readOrbit()
  const radius = THREE.MathUtils.clamp(
    orbit.radius * Math.exp(event.deltaY * 0.0012),
    orbitLimits.minDistance,
    orbitLimits.maxDistance
  )
  setCameraOrbit({ ...orbit, radius })
  emitSceneState()
}

const emitSceneState = () => {
  if (!site.ready) return
  const orbit = readOrbit()
  const payload = {
    position: {
      x: +camera.position.x.toFixed(2),
      y: +camera.position.y.toFixed(2),
      z: +camera.position.z.toFixed(2)
    },
    target: {
      x: +controls.target.x.toFixed(2),
      y: +controls.target.y.toFixed(2),
      z: +controls.target.z.toFixed(2)
    },
    orbit,
    fov: +camera.fov.toFixed(1),
    near: +camera.near.toFixed(2),
    far: +camera.far.toFixed(1),
    sectionMode,
    sectionRatio,
    orbitLimits: {
      minDistance: +orbitLimits.minDistance.toFixed(2),
      maxDistance: +orbitLimits.maxDistance.toFixed(2),
      minPolarAngle: +THREE.MathUtils.radToDeg(orbitLimits.minPolarAngle).toFixed(1),
      maxPolarAngle: +THREE.MathUtils.radToDeg(orbitLimits.maxPolarAngle).toFixed(1)
    },
    meshes: meshStateCache
  }
  const key = JSON.stringify({ ...payload, meshes: undefined })
  if (key === lastEmitted && !meshStateDirty) return
  lastEmitted = key
  meshStateDirty = false
  emit('scene-state', payload)
}

const refreshMeshState = () => {
  meshStateCache = sceneMeshes.map(({ id, label }) => ({
    id,
    label,
    selected: sectionMeshIds.has(id)
  }))
  meshStateDirty = true
}

const updateSectionPlane = () => {
  if (!site.ready) return
  if (sectionMode === 'fixed' && fixedSectionPlane) {
    sectionPlane.copy(fixedSectionPlane)
    return
  }

  const dx = site.modelCenter.x - camera.position.x
  const dz = site.modelCenter.z - camera.position.z
  const length = Math.hypot(dx, dz)
  if (length < 0.5) return
  sectionPlane.normal.set(dx / length, 0, dz / length)

  const nx = sectionPlane.normal.x
  const nz = sectionPlane.normal.z
  const depth = Math.abs(site.size.x * nx) + Math.abs(site.size.z * nz)
  const offset = (sectionRatio / 100 - 0.5) * depth
  sectionPlane.constant = -(nx * site.modelCenter.x + nz * site.modelCenter.z) - offset
}

const onContainerResize = () => {
  const width = sceneContainer.value.clientWidth
  const height = sceneContainer.value.clientHeight
  if (!width || !height) return

  camera.aspect = width / height
  camera.updateProjectionMatrix()
  renderer.setSize(width, height)
}

const animate = (time = 0) => {
  animationFrameId = requestAnimationFrame(animate)
  TWEEN.update()
  controls.update()
  updateSectionPlane()
  if (time - lastEmitTime > 100) {
    lastEmitTime = time
    emitSceneState()
  }
  renderer.render(scene, camera)
}

defineExpose({ resetView, setSceneParams })
</script>

<style scoped>
.scene-container {
  flex: 1 1 0;
  min-width: 0;
  width: 0;
  height: 100%;
  overflow: hidden;
}
</style>
