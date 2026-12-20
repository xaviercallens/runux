/*
 * C twins of RunuX hot paths, for the like-for-like comparison in
 * docs/PERFORMANCE.md. Each function does the same work, with the same data
 * layout and algorithm, as the Rust code it is timed against. Keep the two in
 * step: a change to one side must be made to the other.
 */
#include <stddef.h>
#include <stdint.h>

/* ---- bitmap frame allocator (kcore::bitmap) ---------------------------- */
#define WORDS 4096
struct bitmap {
    uint64_t words[WORDS];
    size_t free;
};
static struct bitmap map;

void c_bitmap_init(size_t first_free)
{
    for (size_t i = 0; i < WORDS; i++)
        map.words[i] = UINT64_MAX;
    map.free = 0;
    for (size_t i = first_free; i < (size_t)WORDS * 64; i++) {
        map.words[i / 64] &= ~(1ULL << (i % 64));
        map.free++;
    }
}

static int bitmap_used(size_t i)
{
    return i >= (size_t)WORDS * 64 || (map.words[i / 64] & (1ULL << (i % 64)));
}

static long bitmap_alloc(void)
{
    for (size_t w = 0; w < WORDS; w++) {
        if (map.words[w] != UINT64_MAX) {
            size_t i = w * 64 + (size_t)__builtin_ctzll(~map.words[w]);
            if (bitmap_used(i))
                return -1;
            map.words[i / 64] |= 1ULL << (i % 64);
            map.free--;
            return (long)i;
        }
    }
    return -1;
}

static int bitmap_release(size_t i)
{
    if (i >= (size_t)WORDS * 64 || !bitmap_used(i))
        return 0;
    map.words[i / 64] &= ~(1ULL << (i % 64));
    map.free++;
    return 1;
}

__attribute__((noinline)) uint64_t c_bitmap_round(uint64_t n)
{
    uint64_t acc = 0;
    for (uint64_t k = 0; k < n; k++) {
        long i = bitmap_alloc();
        acc += (uint64_t)i;
        bitmap_release((size_t)i);
        __asm__ volatile("" ::: "memory");
    }
    return acc;
}

/* ---- first-fit coalescing heap (kcore::heap) --------------------------- */
#define ALIGN 16
#define HEADER 16
#define MIN_BLOCK 32
struct block {
    size_t size;
    struct block *next;
};
static struct block *head;

void c_heap_init(void *start, size_t size)
{
    head = start;
    head->size = size & ~(size_t)(ALIGN - 1);
    head->next = NULL;
}

__attribute__((noinline)) static void *heap_alloc(size_t size)
{
    size_t need;
    if (__builtin_add_overflow(size ? size : 1, HEADER + ALIGN - 1, &need))
        return NULL;
    need &= ~(size_t)(ALIGN - 1);
    if (need < MIN_BLOCK)
        need = MIN_BLOCK;
    for (struct block **link = &head; *link; link = &(*link)->next) {
        struct block *b = *link;
        if (b->size >= need) {
            if (b->size - need >= MIN_BLOCK) {
                struct block *rest = (struct block *)((char *)b + need);
                rest->size = b->size - need;
                rest->next = b->next;
                b->size = need;
                *link = rest;
            } else {
                *link = b->next;
            }
            return (char *)b + HEADER;
        }
    }
    return NULL;
}

__attribute__((noinline)) static void heap_free(void *ptr)
{
    struct block *b = (struct block *)((char *)ptr - HEADER);
    struct block *prev = NULL, *cur = head;
    while (cur && cur < b) {
        prev = cur;
        cur = cur->next;
    }
    b->next = cur;
    if (cur && (char *)b + b->size == (char *)cur) {
        b->size += cur->size;
        b->next = cur->next;
    }
    if (!prev) {
        head = b;
    } else if ((char *)prev + prev->size == (char *)b) {
        prev->size += b->size;
        prev->next = b->next;
    } else {
        prev->next = b;
    }
}

__attribute__((noinline)) uint64_t c_heap_round(uint64_t n)
{
    void *p[8];
    uint64_t acc = 0;
    for (uint64_t k = 0; k < n; k++) {
        for (int i = 0; i < 8; i++)
            p[i] = heap_alloc(32 + 48 * (size_t)i);
        for (int i = 1; i < 8; i += 2)
            heap_free(p[i]);
        for (int i = 0; i < 8; i += 2)
            heap_free(p[i]);
        acc += (uintptr_t)p[7];
    }
    return acc;
}

/* ---- bounded FIFO (kcore::queue) --------------------------------------- */
struct queue {
    uint64_t items[4];
    size_t head, len;
};
static struct queue q;

__attribute__((noinline)) static int queue_push(uint64_t v)
{
    if (q.len == 4)
        return 0;
    q.items[(q.head + q.len) % 4] = v;
    q.len++;
    return 1;
}

__attribute__((noinline)) static int queue_pop(uint64_t *v)
{
    if (q.len == 0)
        return 0;
    *v = q.items[q.head];
    q.head = (q.head + 1) % 4;
    q.len--;
    return 1;
}

__attribute__((noinline)) uint64_t c_queue_round(uint64_t n)
{
    uint64_t acc = 0, v = 0;
    for (uint64_t k = 0; k < n; k++) {
        queue_push(k);
        queue_push(k + 1);
        queue_pop(&v);
        acc += v;
        queue_pop(&v);
        acc += v;
        __asm__ volatile("" ::: "memory");
    }
    return acc;
}

/* ---- page map + unmap (paging.rs); tables must already exist ----------- */
#define PRESENT 1ULL
#define WRITABLE 2ULL
#define HUGE_PAGE (1ULL << 7)
#define ADDR_MASK 0x000FFFFFFFFFF000ULL

/* Same placement as the Rust paging path: one page-aligned block (linker.ld). */
#define HOT_PAGING __attribute__((section(".text.hot.c_paging")))

HOT_PAGING static volatile uint64_t *walk(uint64_t virt)
{
    uint64_t cr3;
    __asm__ volatile("mov %%cr3, %0" : "=r"(cr3));
    volatile uint64_t *table = (volatile uint64_t *)(cr3 & ADDR_MASK);
    for (int shift = 39; shift >= 21; shift -= 9) {
        uint64_t e = table[(virt >> shift) & 0x1FF];
        if (!(e & PRESENT) || (e & HUGE_PAGE))
            return NULL;
        table = (volatile uint64_t *)(e & ADDR_MASK);
    }
    return &table[(virt >> 12) & 0x1FF];
}

static void invlpg(uint64_t virt)
{
    __asm__ volatile("invlpg (%0)" ::"r"(virt) : "memory");
}

HOT_PAGING __attribute__((noinline)) static int map_page(uint64_t virt, uint64_t phys)
{
    volatile uint64_t *slot = walk(virt);
    if (!slot || (*slot & PRESENT))
        return 0;
    *slot = (phys & ADDR_MASK) | PRESENT | WRITABLE;
    invlpg(virt);
    return 1;
}

HOT_PAGING __attribute__((noinline)) static int unmap_page(uint64_t virt)
{
    volatile uint64_t *slot = walk(virt);
    if (!slot || !(*slot & PRESENT))
        return 0;
    *slot = 0;
    invlpg(virt);
    return 1;
}

HOT_PAGING __attribute__((noinline)) uint64_t c_paging_round(uint64_t n, uint64_t virt, uint64_t phys)
{
    uint64_t ok = 0;
    for (uint64_t k = 0; k < n; k++) {
        ok += (uint64_t)map_page(virt, phys);
        ok += (uint64_t)unmap_page(virt);
    }
    return ok;
}

/* ---- memory read bandwidth: sum a 64 KiB buffer ------------------------ */
__attribute__((noinline)) uint64_t c_sum(const uint64_t *buf, size_t words)
{
    uint64_t acc = 0;
    for (size_t i = 0; i < words; i++)
        acc += buf[i];
    return acc;
}

/* ---- interrupt-masking spinlock (sync.rs) ------------------------------ */
static char lock;

__attribute__((noinline)) uint64_t c_spinlock_round(uint64_t n, uint64_t *counter)
{
    for (uint64_t k = 0; k < n; k++) {
        uint64_t flags;
        __asm__ volatile("pushfq; pop %0; cli" : "=r"(flags)::"memory");
        while (__atomic_exchange_n(&lock, 1, __ATOMIC_ACQUIRE))
            __builtin_ia32_pause();
        *counter += 1;
        __atomic_store_n(&lock, 0, __ATOMIC_RELEASE);
        if (flags & (1 << 9))
            __asm__ volatile("sti" ::: "memory");
    }
    return *counter;
}
