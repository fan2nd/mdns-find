<script setup lang="ts">
import { ref, onUnmounted } from 'vue'
import ServiceIcon from './ServiceIcon.vue'

const columns = {
  ip: 'IP＋端口',
  machine: '主机名＋端口',
  application: '应用域名＋端口',
  proxy: '无端口域名',
} as const

interface Service {
  links: Record<keyof typeof columns, string | null>
  name: string
  kind: string
  host: string
  addresses: string[]
  port: number
  txt: string[]
  url: string | null
  proxy: string | null
}
function authority(url: string) { return new URL(url).host }
interface Snapshot { services: Record<string, Service>, error: boolean }

const services = ref<[string,Service][]>([])
const expanded = ref(new Set<string>())
const status = ref('正在连接…')
const stream = new EventSource('/events')
stream.onmessage = ({ data }) => {
  const snapshot: Snapshot = JSON.parse(data)
  services.value = Object.entries(snapshot.services).sort(([,a],[,b]) =>
    Number(!!b.url) - Number(!!a.url) || a.name.localeCompare(b.name, 'zh-CN'))
  for (const id of expanded.value) if (!Object.hasOwn(snapshot.services, id)) expanded.value.delete(id)
  status.value = snapshot.error ? '发现异常，正在重试' : ''
}
stream.onerror = () => { status.value = '连接中断，正在重连' }
onUnmounted(() => stream.close())

function toggle(id: string) {
  if (expanded.value.has(id)) expanded.value.delete(id)
  else expanded.value.add(id)
}
</script>

<template>
  <header>
    <h1><svg viewBox="0 0 40 36" aria-hidden="true">
      <path d="M6 28 20 9 34 28" stroke-width="3"/>
      <circle cx="20" cy="9" r="6"/><circle cx="6" cy="28" r="5"/><circle cx="34" cy="28" r="5"/>
    </svg>局域网服务</h1>
    <div class="header-tools">
      <span role="status" :class="{ pending: status }">{{ status || services.length + ' 个服务' }}</span>
      <a href="/help">帮助</a>
    </div>
  </header>
  <section aria-label="服务列表">
    <div class="grid labels"><span>服务名称</span><span>服务类型</span><span v-for="label in columns" :key="label">{{ label }}</span></div>
    <article v-for="[id, service] in services" :key="id">
      <div class="grid row" @click="toggle(id)">
        <strong><ServiceIcon :kind="service.kind"/><bdi>{{ service.name }}</bdi></strong>
        <code class="kind">{{ service.kind }}</code>
        <div v-for="(label, key) in columns" :key="key" class="entry" :class="{ missing: !service.links[key] && key !== 'ip' }">
          <span>{{ label }}</span>
          <a v-if="service.links[key]" :href="service.links[key]" :title="service.links[key]"
             :aria-label="service.name + ' ' + label + ' ' + service.links[key]"
             target="_blank" rel="noopener noreferrer" @click.stop>
            <bdi>{{ authority(service.links[key]) }}</bdi>
            <svg viewBox="0 0 20 20" aria-hidden="true"><path d="M4 16 16 4M5 4h11v11"/></svg>
          </a>
          <code v-else-if="key === 'ip'">{{ service.addresses[0]?.includes(':') ? '[' + service.addresses[0] + ']' : service.addresses[0] || '—' }}:{{ service.port }}</code>
          <template v-else>—</template>
        </div>
        <button :aria-label="service.name + ' 详情'" :aria-expanded="expanded.has(id)" @click.stop="toggle(id)">
          <svg viewBox="0 0 20 20"><path d="m4 7 6 6 6-6"/></svg>
        </button>
      </div>
      <dl v-if="expanded.has(id)">
        <dt>代理状态</dt><dd>{{ service.proxy || "未代理" }}</dd>
        <dt>主机名</dt><dd>{{ service.host }}</dd>
        <dt>IP 地址</dt><dd>{{ service.addresses.join(' · ') }}</dd>
        <dt>TXT</dt><dd><div v-for="(txt,i) in service.txt" :key="i">{{ txt }}</div>{{ service.txt.length ? '' : '—' }}</dd>
      </dl>
    </article>
    <div v-if="!services.length" class="empty">
      <svg viewBox="0 0 48 48"><circle cx="24" cy="24" r="19"/><circle cx="24" cy="24" r="11"/><path d="M24 24 38 10"/><circle cx="24" cy="24" r="2"/></svg>
      {{ status || '暂未发现局域网服务' }}
    </div>
  </section>
</template>
