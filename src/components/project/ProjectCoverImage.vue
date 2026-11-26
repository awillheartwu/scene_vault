<script setup lang="ts">
import { onBeforeUnmount, onMounted, ref, watch } from "vue";
import { ImageOff } from "@lucide/vue";
import { captureApi } from "@/lib/capture-api";

const props = withDefaults(defineProps<{
  projectId: string;
  coverCaptureItemId: string;
  alt?: string;
}>(), { alt: "" });

const root = ref<HTMLElement | null>(null);
const url = ref<string | null>(null);
let observer: IntersectionObserver | null = null;
let requested = false;
let requestVersion = 0;

function clearUrl() {
  if (url.value) URL.revokeObjectURL(url.value);
  url.value = null;
}

async function loadCover() {
  const version = ++requestVersion;
  clearUrl();
  try {
    const bytes = await captureApi.readProjectCover(props.projectId);
    if (version !== requestVersion) return;
    url.value = URL.createObjectURL(new Blob([bytes], { type: "image/jpeg" }));
  } catch {
    // Keep the existing placeholder when the cover is unavailable.
  }
}

function requestCover() {
  requested = true;
  observer?.disconnect();
  observer = null;
  void loadCover();
}

function onImageError(event: Event) {
  if ((event.currentTarget as HTMLImageElement).src === url.value) clearUrl();
}

onMounted(() => {
  if (typeof IntersectionObserver === "undefined" || !root.value) {
    requestCover();
    return;
  }
  observer = new IntersectionObserver(
    (entries) => {
      if (observer && entries.some((entry) => entry.isIntersecting)) requestCover();
    },
    { rootMargin: "80px" },
  );
  observer.observe(root.value);
});

watch([() => props.projectId, () => props.coverCaptureItemId], () => {
  if (requested) void loadCover();
});

onBeforeUnmount(() => {
  requestVersion += 1;
  observer?.disconnect();
  observer = null;
  clearUrl();
});
</script>

<template>
  <div ref="root" class="h-full w-full">
    <img
      v-if="url"
      :key="url"
      :src="url"
      :alt="alt"
      class="h-full w-full object-cover"
      decoding="async"
      loading="lazy"
      @error="onImageError"
    />
    <div v-else class="grid h-full w-full place-items-center bg-white/5 text-slate-600">
      <ImageOff :size="22" aria-hidden="true" />
    </div>
  </div>
</template>
