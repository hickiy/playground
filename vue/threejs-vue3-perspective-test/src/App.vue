<template>
  <div class="app-container">
    <ThreeScene ref="sceneRef" @scene-state="onSceneState" />
    <aside class="param-panel">
      <h3>场景控制</h3>

      <section class="control-group">
        <h4>OrbitControls 轨道坐标</h4>
        <div class="orbit-slider-list">
          <label class="coordinate-axis">
            <span class="coordinate-axis-label"><span>方位 θ (°)</span><b>{{ sceneState.orbit.theta.toFixed(1) }}</b></span>
            <input class="param-slider" type="range" min="-180" max="180" step="1" :value="sceneState.orbit.theta" @input="updateOrbit('theta', $event)" />
          </label>
          <label class="coordinate-axis">
            <span class="coordinate-axis-label"><span>极角 φ (°)</span><b>{{ sceneState.orbit.phi.toFixed(1) }}</b></span>
            <input class="param-slider" type="range" min="0" max="180" step="1" :value="sceneState.orbit.phi" @input="updateOrbit('phi', $event)" />
          </label>
          <label class="coordinate-axis">
            <span class="coordinate-axis-label"><span>轨道半径</span><b>{{ sceneState.orbit.radius.toFixed(2) }}</b></span>
            <input class="param-slider" type="range" :min="sceneState.orbitLimits.minDistance" :max="sceneState.orbitLimits.maxDistance" step="0.1" :value="sceneState.orbit.radius" @input="updateOrbit('radius', $event)" />
          </label>
        </div>
        <div class="coordinate-readout">
          <span>OrbitControls.target</span>
          <b>{{ formatVector(sceneState.target) }}</b>
        </div>
      </section>

      <section class="control-group">
        <h4>透视相机</h4>
        <CoordinateEditor
          title="相机位置 (world)"
          :value="sceneState.position"
          @change="updateVector('position', $event)"
        />
        <CoordinateEditor
          title="相机目标 (world)"
          :value="sceneState.target"
          @change="updateVector('target', $event)"
        />
        <label class="range-field">
          <span>FOV <b>{{ sceneState.fov.toFixed(1) }}°</b></span>
          <input class="param-slider" type="range" min="20" max="80" step="1" :value="sceneState.fov" @input="updateNumber('fov', $event)" />
        </label>
      </section>

      <section class="control-group">
        <h4>局部剖切</h4>
        <label class="select-field">
          <span>剖切模式</span>
          <select :value="sceneState.sectionMode" @change="updateSectionMode">
            <option value="fixed">固定剖切（冻结当前方向）</option>
            <option value="follow-camera">随相机剖切</option>
          </select>
        </label>
        <label class="range-field">
          <span>剖切比例 <b>{{ sceneState.sectionRatio.toFixed(0) }}%</b></span>
          <input
            type="range"
            min="0"
            max="100"
            step="1"
            :value="sceneState.sectionRatio"
            :disabled="sceneState.sectionMode === 'fixed'"
            class="param-slider"
            @input="updateNumber('sectionRatio', $event)"
          />
        </label>
        <div class="mesh-heading">
          <span>参与剖切的 Mesh</span>
          <span>{{ selectedMeshCount }} / {{ sceneState.meshes.length }}</span>
        </div>
        <div v-if="sceneState.meshes.length" class="mesh-list">
          <label v-for="mesh in sceneState.meshes" :key="mesh.id" class="mesh-option">
            <input
              type="checkbox"
              :checked="mesh.selected"
              @change="toggleMesh(mesh.id, $event)"
            />
            <span :title="mesh.label">{{ mesh.label }}</span>
          </label>
        </div>
        <p v-else class="empty-list">正在载入模型 Mesh…</p>
      </section>

      <div class="actions">
        <button class="reset" @click="resetView">重置场景</button>
        <button class="copy" @click="copySceneParams">{{ copyLabel }}</button>
      </div>
    </aside>
  </div>
</template>

<script setup>
import { computed, defineComponent, h, reactive, ref } from 'vue'
import ThreeScene from './components/ThreeScene.vue'

const CoordinateEditor = defineComponent({
  props: {
    title: { type: String, required: true },
    value: { type: Object, required: true }
  },
  emits: ['change'],
  setup(props, { emit }) {
    return () =>
      h('div', { class: 'coordinate-editor' }, [
        h('div', { class: 'coordinate-title' }, props.title),
        h(
          'div',
          { class: 'coordinate-inputs' },
          ['x', 'y', 'z'].map((axis) => {
            const value = props.value[axis]
            const range = Math.max(100, Math.ceil(Math.abs(value) / 100) * 100 + 100)
            return h('label', { key: axis, class: 'coordinate-axis' }, [
              h('span', { class: 'coordinate-axis-label' }, [
                h('span', axis.toUpperCase()),
                h('b', value.toFixed(2))
              ]),
              h('input', {
                type: 'range',
                min: -range,
                max: range,
                step: '0.1',
                class: 'param-slider',
                value,
                onInput: (event) => emit('change', { axis, value: event })
              })
            ])
          })
        )
      ])
  }
})

const sceneRef = ref(null)
const sceneState = reactive({
  position: { x: 0, y: 0, z: 0 },
  target: { x: 0, y: 0, z: 0 },
  orbit: { theta: 0, phi: 0, radius: 0 },
  fov: 45,
  near: 0.1,
  far: 500,
  sectionMode: 'follow-camera',
  sectionRatio: 50,
  orbitLimits: {
    minDistance: 10,
    maxDistance: 80,
    minPolarAngle: 0,
    maxPolarAngle: 180
  },
  meshes: []
})
const copied = ref('idle')
const selectedMeshCount = computed(() => sceneState.meshes.filter((mesh) => mesh.selected).length)
const copyLabel = computed(() => {
  if (copied.value === 'ok') return '✓ 已复制场景参数'
  if (copied.value === 'fail') return '复制失败，请检查剪贴板权限'
  return '复制场景参数'
})

const onSceneState = (state) => Object.assign(sceneState, state)
const formatVector = (vector) =>
  `(${vector.x.toFixed(2)}, ${vector.y.toFixed(2)}, ${vector.z.toFixed(2)})`

const updateNumber = (key, event) => {
  const value = Number(event.target.value)
  if (Number.isFinite(value)) sceneRef.value?.setSceneParams({ [key]: value })
}

const updateVector = (key, { axis, value: event }) => {
  const value = Number(event.target.value)
  if (!Number.isFinite(value)) return
  sceneRef.value?.setSceneParams({ [key]: { ...sceneState[key], [axis]: value } })
}

const updateOrbit = (key, event) => {
  const value = Number(event.target.value)
  if (!Number.isFinite(value)) return
  sceneRef.value?.setSceneParams({ orbit: { ...sceneState.orbit, [key]: value } })
}

const updateSectionMode = (event) => {
  sceneRef.value?.setSceneParams({ sectionMode: event.target.value })
}

const toggleMesh = (id, event) => {
  const selectedIds = sceneState.meshes
    .filter((mesh) => (mesh.id === id ? event.target.checked : mesh.selected))
    .map((mesh) => mesh.id)
  sceneRef.value?.setSceneParams({ participatingMeshIds: selectedIds })
}

const resetView = () => sceneRef.value?.resetView()

const copySceneParams = async () => {
  const params = {
    position: sceneState.position,
    target: sceneState.target,
    orbit: sceneState.orbit,
    fov: sceneState.fov,
    near: sceneState.near,
    far: sceneState.far,
    orbitLimits: sceneState.orbitLimits,
    sectionMode: sceneState.sectionMode,
    sectionRatio: sceneState.sectionRatio,
    participatingMeshes: sceneState.meshes
      .filter((mesh) => mesh.selected)
      .map(({ id, label }) => ({ id, label }))
  }
  try {
    await navigator.clipboard.writeText(JSON.stringify(params, null, 2))
    copied.value = 'ok'
  } catch (error) {
    console.warn('复制场景参数失败', error)
    copied.value = 'fail'
  }
  setTimeout(() => (copied.value = 'idle'), 1600)
}
</script>

<style scoped>
.app-container {
  display: flex;
  width: 100vw;
  height: 100vh;
  overflow: hidden;
}
h3 {
  margin: 0 0 6px;
  color: #42b883;
  font-size: 17px;
}
p {
  margin: 6px 0;
  color: #c3c8cf;
  font-size: 13px;
  line-height: 1.6;
}
.param-panel {
  box-sizing: border-box;
  flex: 0 0 330px;
  height: 100%;
  max-height: 100%;
  overflow-y: auto;
  padding: 16px 18px 18px;
  border-left: 1px solid #3a3f46;
  background: #121418;
  color: #c3c8cf;
  font-family: sans-serif;
}
.param-panel > h3 {
  margin-bottom: 12px;
  font-size: 15px;
}
.control-group {
  margin-bottom: 12px;
  padding: 10px;
  border: 1px solid #30363e;
  border-radius: 7px;
  background: rgba(255, 255, 255, 0.02);
}
.control-group h4 {
  margin: 0 0 9px;
  color: #42b883;
  font-size: 12px;
  font-weight: 600;
}
.field-grid {
  display: grid;
  grid-template-columns: repeat(2, minmax(0, 1fr));
  gap: 8px;
}
.field-grid label,
.param-panel :deep(.coordinate-axis) {
  display: flex;
  min-width: 0;
  flex-direction: column;
  gap: 4px;
  color: #929aa5;
  font-size: 11px;
}
.param-panel :deep(.coordinate-axis-label) {
  display: flex;
  justify-content: space-between;
}
.param-panel :deep(.coordinate-axis-label b) {
  color: #fff;
  font-size: inherit;
  font-variant-numeric: tabular-nums;
}
.field-grid input,
.select-field select {
  box-sizing: border-box;
  width: 100%;
  min-width: 0;
  padding: 6px 7px;
  border: 1px solid #3a3f46;
  border-radius: 4px;
  outline: none;
  background: #171a1f;
  color: #f3f5f7;
  font: inherit;
  font-size: 12px;
  font-variant-numeric: tabular-nums;
}
.field-grid input:focus,
.select-field select:focus {
  border-color: #42b883;
}
.param-panel :deep(.coordinate-editor) {
  margin-bottom: 9px;
}
.param-panel :deep(.coordinate-title),
.mesh-heading {
  display: flex;
  justify-content: space-between;
  margin-bottom: 5px;
  color: #929aa5;
  font-size: 11px;
}
.param-panel :deep(.coordinate-inputs) {
  display: grid;
  gap: 7px;
}
.orbit-slider-list {
  display: grid;
  gap: 9px;
}
.param-panel :deep(.param-slider) {
  display: block;
  box-sizing: border-box;
  width: 100%;
  height: 16px;
  margin: 0;
  padding: 0;
  appearance: none;
  background: transparent;
  cursor: pointer;
}
.param-panel :deep(.param-slider::-webkit-slider-runnable-track) {
  height: 4px;
  border-radius: 2px;
  background: #3a3f46;
}
.param-panel :deep(.param-slider::-moz-range-track) {
  height: 4px;
  border-radius: 2px;
  background: #3a3f46;
}
.param-panel :deep(.param-slider::-webkit-slider-thumb) {
  width: 12px;
  height: 12px;
  margin-top: -4px;
  appearance: none;
  border: 0;
  border-radius: 50%;
  background: #42b883;
}
.param-panel :deep(.param-slider::-moz-range-thumb) {
  width: 12px;
  height: 12px;
  border: 0;
  border-radius: 50%;
  background: #42b883;
}
.coordinate-readout {
  display: flex;
  flex-direction: column;
  gap: 4px;
  margin-top: 9px;
  color: #929aa5;
  font-size: 11px;
}
.coordinate-readout b {
  color: #fff;
  font-variant-numeric: tabular-nums;
}
.range-field {
  display: block;
  margin: 10px 0;
  font-size: 12px;
}
.range-field > span {
  display: flex;
  justify-content: space-between;
  margin-bottom: 4px;
}
.range-field b,
.mesh-heading span:last-child {
  color: #fff;
  font-variant-numeric: tabular-nums;
}
.range-field input:disabled {
  cursor: not-allowed;
  opacity: 0.45;
}
.select-field {
  display: flex;
  flex-direction: column;
  gap: 5px;
  font-size: 11px;
}
.mesh-heading {
  margin: 12px 0 6px;
}
.mesh-list {
  max-height: 150px;
  overflow-y: auto;
  border: 1px solid #30363e;
  border-radius: 4px;
}
.mesh-option {
  display: flex;
  align-items: center;
  gap: 7px;
  padding: 6px 8px;
  font-size: 11px;
}
.mesh-option + .mesh-option {
  border-top: 1px solid #292e35;
}
.mesh-option input {
  accent-color: #42b883;
}
.mesh-option span {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.empty-list {
  color: #89919b;
  font-size: 11px;
}
.actions {
  display: grid;
  gap: 8px;
}
.actions button {
  width: 100%;
  padding: 9px 0;
  border: 1px solid #3a3f46;
  border-radius: 6px;
  background: #232830;
  color: #c3c8cf;
  cursor: pointer;
  font-size: 12px;
  transition: all 0.2s;
}
.actions .reset {
  border-color: #5d5230;
  color: #ffd166;
}
.actions .reset:hover {
  border-color: #ffd166;
  background: #ffd166;
  color: #14161a;
}
.actions .copy {
  border-color: #2f5c46;
  color: #42b883;
}
.actions .copy:hover {
  border-color: #42b883;
  background: #42b883;
  color: #14161a;
}
</style>
