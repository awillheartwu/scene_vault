<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref, shallowRef, watch } from "vue";
import { ImageOff } from "@lucide/vue";
import { captureApi, pathMimeType, type CaptureItem } from "@/lib/capture-api";
import { subscribeCaptureImageUpdates } from "@/lib/capture-image-updates";
import { captureVariantReadReason, type CaptureFileVariant } from "./capture-file-state";
import { reportImageLoadTiming } from "@/lib/image-performance";

const props = withDefaults(defineProps<{
  item: CaptureItem;
  variant?: CaptureFileVariant;
  /** Tries this variant when the primary one cannot be read (e.g. no avatar). */
  fallbackVariant?: CaptureFileVariant;
  /** "thumb" loads the cached 320px JPEG; "full" reads the original file. */
  size?: "thumb" | "full" | "auto";
  /** In auto mode, switch to the original once the rendered width exceeds this value. */
  fullWidthThreshold?: number;
  alt?: string;
}>(), {
  variant: "source",
  size: "thumb",
  fullWidthThreshold: 360,
  alt: "截图缩略图",
});
const root = ref<HTMLElement | null>(null);
const url = ref<string | null>(null);
const automaticSize = ref<"thumb" | "full">("thumb");
let observer: IntersectionObserver | null = null;
let resizeObserver: ResizeObserver | null = null;
let requested = false;
let unsubscribe: (() => void) | undefined;
const eventItem = shallowRef<CaptureItem | null>(null);
const imageItem = computed(() => {
  const incoming = eventItem.value;
  if (!incoming || incoming.id !== props.item.id) return props.item;
  // Parent lists can lag behind the completion event; avatar stubs have no date.
  return Date.parse(props.item.updatedAt) > Date.parse(incoming.updatedAt)
    ? props.item : incoming;
});
watch(() => props.item.id, (id) => {
  unsubscribe?.();
  eventItem.value = null;
  unsubscribe = subscribeCaptureImageUpdates(id, (item) => {
    const previous = imageItem.value;
    if (Date.parse(item.updatedAt) < Date.parse(previous.updatedAt)) return;
    eventItem.value = item;
  });
}, { immediate: true });

let requestVersion = 0;
let activeVariants: CaptureFileVariant[] = [];
let activeVariantIndex = -1;
let imageTiming: {
  captureItemId: string;
  variant: string;
  kind: "thumb" | "full";
  started: number;
  published: number;
  metrics: Record<string, number>;
} | null = null;

function variantMimeType(item: CaptureItem, variant: CaptureFileVariant): string {
  if (variant === "destination") {
    return pathMimeType(item.destinationPath || item.sourcePath);
  }
  if (variant === "annotated") {
    return pathMimeType(item.annotatedPath || item.sourcePath);
  }
  if (variant === "avatar") {
    return pathMimeType(item.avatarPath || item.destinationAvatarPath || item.sourcePath);
  }
  return pathMimeType(item.sourcePath);
}

function finishImageTiming(outcome: "ok" | "failed" | "cancelled") {
  const timing = imageTiming;
  if (!timing) return;
  imageTiming = null;
  timing.metrics.total_ms = performance.now() - timing.started;
  reportImageLoadTiming(timing.captureItemId, timing.variant, timing.kind, timing.metrics, outcome);
}

function onImageLoad(event: Event) {
  if ((event.target as HTMLImageElement).src !== url.value || !imageTiming) return;
  imageTiming.metrics.load_event_ms = performance.now() - imageTiming.published;
  finishImageTiming("ok");
}

function onImageError(event: Event) {
  if ((event.target as HTMLImageElement).src !== url.value) return;
  const failedUrl = url.value;
  url.value = null;
  if (failedUrl) URL.revokeObjectURL(failedUrl);
  const nextIndex = activeVariantIndex + 1;
  if (nextIndex < activeVariants.length) {
    void loadFromVariantIndex(requestVersion, nextIndex);
    return;
  }
  finishImageTiming("failed");
}

function resolvedSize(): "thumb" | "full" {
  return props.size === "auto" ? automaticSize.value : props.size;
}

function updateAutomaticSize(width: number) {
  if (props.size !== "auto") return;
  automaticSize.value = width > props.fullWidthThreshold ? "full" : "thumb";
}

async function loadFromVariantIndex(version: number, startIndex: number) {
  const imageSize = resolvedSize();
  const item = imageItem.value;
  const timing = imageTiming ?? {
    captureItemId: item.id,
    variant: props.variant,
    kind: imageSize,
    started: performance.now(),
    published: 0,
    metrics: {} as Record<string, number>,
  };
  imageTiming = timing;

  for (let index = startIndex; index < activeVariants.length; index += 1) {
    const variant = activeVariants[index];
    // Known-missing, replaced or unreachable files must not trigger pointless
    // image reads; the backend state is authoritative when present.
    if (captureVariantReadReason(item, variant)) continue;
    activeVariantIndex = index;
    timing.variant = variant;
    let loadedKind: "thumb" | "full" = imageSize;
    timing.kind = loadedKind;
    try {
      let bytes: ArrayBuffer;
      const readStarted = performance.now();
      try {
        try {
          bytes = imageSize === "full"
            ? await captureApi.readImage(item.id, variant)
            : await captureApi.readThumbnail(item.id, variant);
        } catch (error) {
          if (version !== requestVersion) return;
          if (imageSize === "full") throw error;
          loadedKind = "full";
          timing.kind = "full";
          bytes = await captureApi.readImage(item.id, variant);
        }
      } finally {
        timing.metrics.read_ms = (timing.metrics.read_ms ?? 0) + performance.now() - readStarted;
      }
      if (version !== requestVersion) return;
      const blobStarted = performance.now();
      const nextUrl = URL.createObjectURL(
        new Blob([bytes], {
          type: loadedKind === "full"
            ? variantMimeType(item, variant)
            : "image/jpeg",
        }),
      );
      timing.metrics.blob_ms = performance.now() - blobStarted;
      if (version !== requestVersion) {
        URL.revokeObjectURL(nextUrl);
        return;
      }
      timing.published = performance.now();
      url.value = nextUrl;
      return;
    } catch {
      if (version !== requestVersion) return;
      /* try the next variant */
    }
  }
  if (version === requestVersion) finishImageTiming("failed");
}

async function loadImage() {
  finishImageTiming("cancelled");
  const version = ++requestVersion;
  const imageSize = resolvedSize();
  const item = imageItem.value;
  imageTiming = {
    captureItemId: item.id,
    variant: props.variant,
    kind: imageSize,
    started: performance.now(),
    published: 0,
    metrics: {},
  };
  if (url.value) URL.revokeObjectURL(url.value);
  url.value = null;
  activeVariants =
    props.fallbackVariant && props.fallbackVariant !== props.variant
      ? [props.variant, props.fallbackVariant]
      : [props.variant];
  activeVariantIndex = -1;
  await loadFromVariantIndex(version, 0);
}

function requestImage() {
  if (requested) return;
  requested = true;
  observer?.disconnect();
  observer = null;
  void loadImage();
}

onMounted(() => {
  updateAutomaticSize(root.value?.getBoundingClientRect().width ?? 0);
  if (props.size === "auto" && typeof ResizeObserver !== "undefined" && root.value) {
    resizeObserver = new ResizeObserver((entries) => {
      const width = entries.find((entry) => entry.target === root.value)?.contentRect.width;
      if (width != null) updateAutomaticSize(width);
    });
    resizeObserver.observe(root.value);
  }
  if (typeof IntersectionObserver === "undefined" || !root.value) {
    requestImage();
    return;
  }
  observer = new IntersectionObserver(
    (entries) => {
      if (entries.some((entry) => entry.isIntersecting)) requestImage();
    },
    { rootMargin: "80px" },
  );
  observer.observe(root.value);
});
// Business updates and duplicate events do not change the actual picture.
// Compare only the file identity/readability of the requested variants.
function variantKey(item: CaptureItem, variant: CaptureFileVariant) {
  const readable = captureVariantReadReason(item, variant);
  if (variant === "source") {
    return [variant, item.sourcePath, item.fileSize, item.modifiedAtMs, item.contentHash, readable];
  }
  if (variant === "destination") {
    return [variant, item.destinationPath, item.archivedAt, readable];
  }
  const local = variant === "avatar" ? item.avatarPath : item.annotatedPath;
  return [variant, local, variant === "avatar" ? item.destinationAvatarPath : null,
    item.processedAt, item.processingVersion,
    variant === "avatar" && !local ? item.archivedAt : null, readable];
}
const imageKey = computed(() => {
  const item = imageItem.value;
  return JSON.stringify([item.id, resolvedSize(), variantKey(item, props.variant),
    props.fallbackVariant ? variantKey(item, props.fallbackVariant) : null]);
});
watch(imageKey, () => {
  requestVersion += 1;
  if (requested) void loadImage();
});
onBeforeUnmount(() => {
  finishImageTiming("cancelled");
  requestVersion += 1;
  unsubscribe?.();
  observer?.disconnect();
  resizeObserver?.disconnect();
  if (url.value) URL.revokeObjectURL(url.value);
});
</script>

<template>
  <div ref="root" class="h-full w-full">
    <img
      v-if="url"
      :src="url"
      :alt="alt"
      class="h-full w-full object-cover"
      decoding="async"
      loading="lazy"
      @load="onImageLoad"
      @error="onImageError"
    />
    <div v-else class="grid h-full w-full place-items-center bg-white/5 text-slate-600">
      <ImageOff :size="22" aria-hidden="true" />
    </div>
  </div>
</template>
