import { useEffect, useRef } from 'react';
import { useInfiniteQuery, useQueryClient, type InfiniteData } from '@tanstack/react-query';
import { isDesktop, listTasks, normalizeError } from './bridge';
import type { TasksListResult } from './contracts';

export function useProjectTasks(projectId: string, enabled = true) {
  const client = useQueryClient();
  const expired = useRef({ projectId, cursors: new Set<string>() });
  if (expired.current.projectId !== projectId) expired.current = { projectId, cursors: new Set() };
  const query = useInfiniteQuery({
    queryKey: ['tasks', projectId],
    queryFn: async ({ pageParam }) => {
      const page = await listTasks(projectId, pageParam);
      const known = client.getQueryData<InfiniteData<TasksListResult, string | undefined>>(['tasks', projectId])?.pageParams ?? [];
      const position = known.indexOf(pageParam);
      const previous = position < 0 ? known : known.slice(0, position);
      if (page.next_cursor && (page.next_cursor === pageParam || previous.includes(page.next_cursor))) throw {
        code: 'IO_ERROR', message: 'Служба вернула повторный курсор. Обновите список задач.', retryable: true, field_errors: {}, request_id: null, current: null,
      };
      return page;
    },
    initialPageParam: undefined as string | undefined,
    getNextPageParam: result => result.next_cursor ?? undefined,
    enabled: isDesktop && Boolean(projectId) && enabled,
    refetchInterval: enabled ? 2000 : false,
    refetchIntervalInBackground: false,
  });
  useEffect(() => {
    if (enabled && query.error && normalizeError(query.error).code === 'CURSOR_EXPIRED') {
      const cursor = query.data?.pages.at(-1)?.next_cursor ?? '<initial>';
      if (expired.current.cursors.has(cursor)) return;
      expired.current.cursors.add(cursor);
      void client.resetQueries({ queryKey: ['tasks', projectId], exact: true });
    }
  }, [enabled, query.error, query.data, projectId, client]);
  return query;
}
