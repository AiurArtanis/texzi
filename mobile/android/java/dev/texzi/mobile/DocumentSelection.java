package dev.texzi.mobile;

/** The UI thread owns one active document and at most one proposed replacement. */
final class DocumentSelection<T> {
    private String activeId;
    private T active;
    private String pendingId;
    private T pending;
    private long sequence;

    boolean isActive(String id) {
        return activeId == null ? id == null : activeId.equals(id);
    }

    T active(String id) {
        return isActive(id) ? active : null;
    }

    String offer(T document) {
        pendingId = Long.toString(++sequence);
        pending = document;
        return pendingId;
    }

    void finish(String id, boolean accepted) {
        if (pendingId == null || !pendingId.equals(id)) return;
        if (accepted) {
            activeId = pendingId;
            active = pending;
        }
        pendingId = null;
        pending = null;
    }
}
