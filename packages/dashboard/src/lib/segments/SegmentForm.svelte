<script lang="ts">
  import { createMutation } from 'cachebay/svelte';
  import {
    SaveSegmentDocument,
    type SaveSegmentMutation,
    type SegmentsQuery,
  } from '../graphql/generated';
  import { dataOrThrow } from '../graphql/errors';
  import type { SegmentDefinition } from '../client/types';
  import SegmentEditor from './SegmentEditor.svelte';
  let {
    projectId,
    segment,
    funnels,
    onsaved,
    oncancel,
    busy = $bindable(false),
    onfunnelschanged,
  }: {
    projectId: string;
    segment?: SegmentsQuery['project']['segments'][number];
    funnels: { key: string; name: string }[];
    onsaved: (id: string) => Promise<void>;
    oncancel: () => void;
    busy?: boolean;
    onfunnelschanged: () => Promise<void>;
  } = $props();
  const save = createMutation({ query: SaveSegmentDocument });
  async function submit(definition: SegmentDefinition, fireExisting: boolean) {
    busy = true;
    try {
      const data = dataOrThrow<SaveSegmentMutation>(
        await save.execute({
          projectId,
          definition,
          enabled: segment?.enabled ?? true,
          fireExisting,
        }),
      );
      await onsaved(data.saveSegment.id);
    } finally {
      busy = false;
    }
  }
</script>

<SegmentEditor
  definition={segment?.definition as SegmentDefinition | undefined}
  fireExisting={segment?.fireExisting ?? false}
  {busy}
  {funnels}
  {projectId}
  {onfunnelschanged}
  onsave={submit}
  {oncancel}
/>
