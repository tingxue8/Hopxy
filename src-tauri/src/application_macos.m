#import <AppKit/AppKit.h>
#import <CoreGraphics/CoreGraphics.h>
#include <arpa/inet.h>
#include <libproc.h>
#include <sys/proc_info.h>
#include <unistd.h>

static BOOL has_socket(pid_t pid, uint32_t source_ip, uint16_t source_port,
                       uint32_t proxy_ip, uint16_t proxy_port) {
    int bytes = proc_pidinfo(pid, PROC_PIDLISTFDS, 0, NULL, 0);
    if (bytes <= 0) return NO;
    bytes += 32 * sizeof(struct proc_fdinfo);
    struct proc_fdinfo *fds = malloc((size_t)bytes);
    if (!fds) return NO;
    int count = proc_pidinfo(pid, PROC_PIDLISTFDS, 0, fds, bytes) / sizeof(*fds);
    BOOL found = NO;
    for (int i = 0; i < count && !found; i++) {
        if (fds[i].proc_fdtype != PROX_FDTYPE_SOCKET) continue;
        struct socket_fdinfo socket;
        if (proc_pidfdinfo(pid, fds[i].proc_fd, PROC_PIDFDSOCKETINFO, &socket, sizeof(socket)) != sizeof(socket)
            || socket.psi.soi_kind != SOCKINFO_TCP) continue;
        const struct in_sockinfo *endpoints = &socket.psi.soi_proto.pri_tcp.tcpsi_ini;
        found = (endpoints->insi_vflag & INI_IPV4)
            && ntohs((uint16_t)endpoints->insi_lport) == source_port
            && ntohs((uint16_t)endpoints->insi_fport) == proxy_port
            && ntohl(endpoints->insi_laddr.ina_46.i46a_addr4.s_addr) == source_ip
            && ntohl(endpoints->insi_faddr.ina_46.i46a_addr4.s_addr) == proxy_ip;
    }
    free(fds);
    return found;
}

pid_t relay_socket_owner(uint32_t source_ip, uint16_t source_port,
                         uint32_t proxy_ip, uint16_t proxy_port) {
    uid_t uid = geteuid();
    int bytes = proc_listpids(PROC_UID_ONLY, uid, NULL, 0);
    if (bytes <= 0) return 0;
    bytes += 32 * sizeof(pid_t);
    pid_t *pids = malloc((size_t)bytes);
    if (!pids) return 0;
    int count = proc_listpids(PROC_UID_ONLY, uid, pids, bytes) / sizeof(*pids);
    pid_t owner = 0;
    for (int i = 0; i < count && !owner; i++) {
        if (pids[i] > 0 && has_socket(pids[i], source_ip, source_port, proxy_ip, proxy_port)) {
            owner = pids[i];
        }
    }
    free(pids);
    return owner;
}

static NSData *png_thumbnail(NSImage *image) {
    CGImageRef source = [image CGImageForProposedRect:NULL context:nil hints:nil];
    if (!source) return nil;
    CGColorSpaceRef space = CGColorSpaceCreateDeviceRGB();
    CGContextRef context = CGBitmapContextCreate(NULL, 32, 32, 8, 0, space, kCGImageAlphaPremultipliedLast);
    CGColorSpaceRelease(space);
    if (!context) return nil;
    CGContextSetInterpolationQuality(context, kCGInterpolationHigh);
    CGContextDrawImage(context, CGRectMake(0, 0, 32, 32), source);
    CGImageRef thumbnail = CGBitmapContextCreateImage(context);
    CGContextRelease(context);
    if (!thumbnail) return nil;
    NSBitmapImageRep *rep = [[NSBitmapImageRep alloc] initWithCGImage:thumbnail];
    CGImageRelease(thumbnail);
    return [rep representationUsingType:NSBitmapImageFileTypePNG properties:@{}];
}

size_t relay_application_metadata(pid_t pid, const char *executable, char *name, size_t name_capacity,
                                  char *bundle_id, size_t bundle_capacity, uint8_t *icon, size_t icon_capacity) {
    @autoreleasepool {
        NSRunningApplication *app = [NSRunningApplication runningApplicationWithProcessIdentifier:pid];
        NSString *path = [NSString stringWithUTF8String:executable];
        NSString *bundle_path = nil;
        // Network helpers often have their own nested bundle and no branded icon.
        for (NSString *parent = path.stringByDeletingLastPathComponent; parent.length > 1;
             parent = parent.stringByDeletingLastPathComponent) {
            if ([parent.pathExtension caseInsensitiveCompare:@"app"] == NSOrderedSame) bundle_path = parent;
        }
        NSBundle *bundle = bundle_path ? [NSBundle bundleWithPath:bundle_path] : nil;
        BOOL use_running_app = !bundle || [bundle_path isEqualToString:app.bundleURL.path];
        id bundle_name = [bundle objectForInfoDictionaryKey:@"CFBundleDisplayName"];
        if (![bundle_name isKindOfClass:[NSString class]]) bundle_name = [bundle objectForInfoDictionaryKey:@"CFBundleName"];
        NSString *label = use_running_app ? app.localizedName : nil;
        if (!label && [bundle_name isKindOfClass:[NSString class]]) label = bundle_name;
        if (!label) label = path.lastPathComponent;
        if (label) [label getCString:name maxLength:name_capacity encoding:NSUTF8StringEncoding];
        NSString *identifier = bundle.bundleIdentifier ?: app.bundleIdentifier;
        [identifier getCString:bundle_id maxLength:bundle_capacity encoding:NSUTF8StringEncoding];
        NSImage *image = use_running_app ? app.icon : nil;
        if (!image && path) image = [[NSWorkspace sharedWorkspace] iconForFile:bundle_path ?: path];
        NSData *png = png_thumbnail(image);
        if (!png || png.length > icon_capacity) return 0;
        [png getBytes:icon length:png.length];
        return png.length;
    }
}
