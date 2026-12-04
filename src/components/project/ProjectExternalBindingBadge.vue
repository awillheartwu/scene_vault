<script setup lang="ts">
import { Link2 } from "@lucide/vue";

defineProps<{ summary: string }>();
</script>

<template>
  <span
    class="project-external-binding-badge"
    role="img"
    aria-label="已绑定作品"
    :title="`已绑定作品\n${summary}`"
  >
    <Link2 :size="11" aria-hidden="true" />
  </span>
</template>

<style scoped>
.project-external-binding-badge {
  flex: none;
  justify-content: center;
}
</style>
