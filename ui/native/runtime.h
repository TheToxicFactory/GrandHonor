#pragma once
#include <appmodel.h>

namespace gh {
// Resolve Microsoft's signed framework in the current user's package graph. The
// dependency is process-scoped and only exists while the panel is running.
struct Runtime {
    PWSTR id{};
    PACKAGEDEPENDENCY_CONTEXT context{};
    bool attach() {
        PACKAGE_VERSION minimum{};
        minimum.Major = 2;
        if (FAILED(TryCreatePackageDependency(nullptr, L"Microsoft.WindowsAppRuntime.2_8wekyb3d8bbwe",
                                              minimum, PackageDependencyProcessorArchitectures_X64,
                                              PackageDependencyLifetimeKind_Process, nullptr,
                                              CreatePackageDependencyOptions_None, &id)))
            return false;
        return SUCCEEDED(AddPackageDependency(id, 0, AddPackageDependencyOptions_None, &context, nullptr));
    }
    ~Runtime() {
        if (context)
            RemovePackageDependency(context);
        if (id) {
            DeletePackageDependency(id);
            HeapFree(GetProcessHeap(), 0, id);
        }
    }
};
} // namespace gh
