# Microsoft primary source: Windows processor efficiency class 2

Retrieved 2026-12-06 using the GitHub file API from Microsoft-owned win32metadata.

Source: https://github.com/microsoft/win32metadata/blob/main/generation/WinSDK/RecompiledIdlHeaders/um/winnt.h

File blob SHA: `9cff0d5c088d98294c8def907a47a0ed9c650521`.

The cached windows-rs 0.61.3 metadata predates these definitions. Current Microsoft `winnt.h` explicitly defines the following; availability on a particular Windows build is still checked by PowerReadAC/DCValueIndex before any write.

## GUID_PROCESSOR_THROTTLE_MAXIMUM_2

Source line 17669.

```c
DEFINE_GUID( GUID_PROCESSOR_THROTTLE_MAXIMUM_2, 0xBC5038F7, 0x23E0, 0x4960, 0x96, 0xDA, 0x33, 0xAB, 0xAF, 0x59, 0x35, 0xEE );

```

## GUID_PROCESSOR_THROTTLE_MINIMUM_2

Source line 17697.

```c
DEFINE_GUID( GUID_PROCESSOR_THROTTLE_MINIMUM_2, 0x893DEE8E, 0x2BEF, 0x41E0, 0x89, 0xC6, 0xB5, 0x5D, 0x09, 0x29, 0x96, 0x4E );

```

## GUID_PROCESSOR_FREQUENCY_LIMIT_2

Source line 17712.

```c
DEFINE_GUID(GUID_PROCESSOR_FREQUENCY_LIMIT_2,
0x75b0ae3f, 0xbce0, 0x45a7, 0x8c, 0x89, 0xc9, 0x61, 0x1c, 0x25, 0xe1, 0x02);
```

## GUID_PROCESSOR_PERF_ENERGY_PERFORMANCE_PREFERENCE_2

Source line 17937.

```c
DEFINE_GUID(GUID_PROCESSOR_PERF_ENERGY_PERFORMANCE_PREFERENCE_2,
0x36687f9e, 0xe3a5, 0x4dbf, 0xb1, 0xdc, 0x15, 0xeb, 0x38, 0x1c, 0x68, 0x65);
```

The source comments explicitly name processor efficiency class 2 for maximum/minimum state and energy preference. They do not prove a specific mapping of class numbers to P/E/LP-E hardware on the user's machine. No ownership/journal entries are deleted by the new class coverage.

