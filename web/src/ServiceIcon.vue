<script setup lang="ts">
import { computed } from 'vue'
const props = defineProps<{ kind: string }>()
const icon = computed(() => {
  const type = props.kind.split('.')[0]
  if (type === '_raop') return ['#a2469d','M9 17V5l11-2v12M9 17a3 3 0 1 1-6 0 3 3 0 1 1 6 0m11-2a3 3 0 1 1-6 0 3 3 0 1 1 6 0M9 9l11-2']
  if (type === '_airplay') return ['#087d85','M5 17H2V4h20v13h-3M12 13l6 8H6z']
  if (type.includes('ssh')) return ['#4356ae','M2 4h20v16H2zM6 9l3 3-3 3m6 0h5']
  if (type === '_vault') return ['#7542db','M6 10h12q2 0 2 2v8H4v-8q0-2 2-2M7 10V7a5 5 0 0 1 10 0v3m-5 4v2']
  if (/print|ipp/.test(type)) return [type === '_labelprinter' ? '#b95b09' : '#be397c','M6 8V3h12v5M6 17H2V8h20v9h-4M6 14h12v7H6zM17 11h1']
  if (['_http','_https'].includes(type)) return ['#1471da','M2 12a10 10 0 1 0 20 0 10 10 0 1 0-20 0M2 12h20M12 2q-9 10 0 20 9-10 0-20']
  if (['_smb','_afpovertcp','_nfs'].includes(type)) return ['#138651','M3 4h18v6H3zM3 14h18v6H3zM16 7h1m-1 10h1']
  return ['#4169ce','M4 4h16v13H4zM2 20h20']
})
</script>
<template><svg viewBox="0 0 24 24" aria-hidden="true" :style="{ color: icon[0] }"><path :d="icon[1]"/></svg></template>
