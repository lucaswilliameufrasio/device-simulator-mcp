#include <errno.h>
#include <fcntl.h>
#include <linux/uinput.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/ioctl.h>
#include <unistd.h>

static int fd;

static void fail(const char *operation) {
    printf("error %s: %s\n", operation, strerror(errno));
    exit(1);
}

#define CHECK(request, arg) do { \
    if (ioctl(fd, request, arg) < 0) fail(#request); \
} while (0)

static void destroy(void) {
    int result = ioctl(fd, UI_DEV_DESTROY);
    if (result < 0) printf("error UI_DEV_DESTROY: %s\n", strerror(errno));
    close(fd);
    if (result < 0) _Exit(1);
}

static void axis(int code, int min, int max) {
    struct uinput_abs_setup a = {
        .code = code, .absinfo = {.minimum = min, .maximum = max}
    };
    CHECK(UI_SET_ABSBIT, code);
    CHECK(UI_ABS_SETUP, &a);
}

static void create(void) {
    fd = open("/dev/uinput", O_WRONLY | O_NONBLOCK | O_CLOEXEC);
    if (fd < 0) fail("open /dev/uinput");
    CHECK(UI_SET_EVBIT, EV_SYN);
    CHECK(UI_SET_EVBIT, EV_KEY);
    CHECK(UI_SET_EVBIT, EV_ABS);
    CHECK(UI_SET_KEYBIT, BTN_TOUCH);
    CHECK(UI_SET_KEYBIT, BTN_TOOL_FINGER);
    CHECK(UI_SET_PROPBIT, INPUT_PROP_DIRECT);
    axis(ABS_X, 0, 32767);
    axis(ABS_Y, 0, 32767);
    axis(ABS_MT_SLOT, 0, 9);
    axis(ABS_MT_TRACKING_ID, -1, 65535);
    axis(ABS_MT_POSITION_X, 0, 32767);
    axis(ABS_MT_POSITION_Y, 0, 32767);
    struct uinput_setup setup = {
        .id = {BUS_VIRTUAL, 0x1d6b, 0x0104, 1},
        .name = "uitouch-virtual-touchscreen"
    };
    CHECK(UI_DEV_SETUP, &setup);
    CHECK(UI_DEV_CREATE, 0);
    if (atexit(destroy)) exit(1);
    usleep(250000);
}

static void emit(int type, int code, int value) {
    struct input_event e = {.type = type, .code = code, .value = value};
    if (write(fd, &e, sizeof(e)) != sizeof(e)) fail("write event");
}

static void position(int x, int y) {
    emit(EV_ABS, ABS_MT_POSITION_X, x);
    emit(EV_ABS, ABS_MT_POSITION_Y, y);
    emit(EV_ABS, ABS_X, x);
    emit(EV_ABS, ABS_Y, y);
}

static void contact(int active) {
    emit(EV_KEY, BTN_TOUCH, active);
    emit(EV_KEY, BTN_TOOL_FINGER, active);
    emit(EV_SYN, SYN_REPORT, 0);
}

static void gesture(int x, int y, int end_x, int end_y, int ms) {
    static unsigned tracking;
    emit(EV_ABS, ABS_MT_SLOT, 0);
    emit(EV_ABS, ABS_MT_TRACKING_ID, ++tracking & 65535);
    position(x, y);
    contact(1);
    int steps = (ms + 15) / 16;
    for (int i = 1; i <= steps; ++i) {
        usleep(ms * 1000 / steps);
        if (x != end_x || y != end_y) {
            position(x + (end_x - x) * i / steps, y + (end_y - y) * i / steps);
            emit(EV_SYN, SYN_REPORT, 0);
        }
    }
    emit(EV_ABS, ABS_MT_TRACKING_ID, -1);
    contact(0);
}

int main(void) {
    setbuf(stdout, NULL);
    create();
    puts("ready");
    char line[128];
    while (fgets(line, sizeof(line), stdin)) {
        if (!strcmp(line, "quit\n")) break;
        unsigned x, y, ex, ey, ms;
        char extra;
        if (sscanf(line, "touch %5u %5u %5u %5u %5u %c", &x, &y, &ex, &ey, &ms, &extra) != 5 ||
            x > 32767 || y > 32767 || ex > 32767 || ey > 32767 || !ms || ms > 10000) {
            puts("error invalid gesture");
            return 1;
        }
        gesture(x, y, ex, ey, ms);
        puts("ok");
    }
    return 0;
}
