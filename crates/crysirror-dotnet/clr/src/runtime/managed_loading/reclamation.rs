//! Collectible loader allocations are graph vertices, not permanent domain
//! roots. The GC follows metadata edges from live objects/frames and follows
//! private statics only when their owning loader allocation is marked.
use super::*;
use crate::heap::MetadataRoots;

pub(super) fn prepare_owner(vm: &mut Runtime, context: usize) -> Result<Option<ObjectRef>> {
    if !vm.managed_loading.collectible[context]
        || vm.managed_loading.loader_owners.contains_key(&context) { return Ok(None); }
    vm.managed_loading.loader_owners.try_reserve(1)
        .map_err(|e| Error::ResourceLimit(e.to_string()))?;
    if vm.managed_loading.tombstone.is_none() {
        vm.managed_loading.tombstone = Some(Arc::new(Assembly::unloaded_placeholder()));
    }
    let ty = vm.builtin_type("UnityClr.LoadContextReleaseOwner");
    vm.heap.allocate(ObjectData::Instance { ty, fields: crate::value::FieldMap::new() }).map(Some)
}

fn add_owned(graph: &mut MetadataRoots, roots: &mut Vec<Value>, owners: HashSet<ObjectRef>, values: &[Value]) {
    if owners.is_empty() { roots.extend_from_slice(values); }
    else { for owner in owners { graph.objects.entry(owner).or_default().extend_from_slice(values); } }
}

impl Runtime {
    pub(in crate::runtime) fn capture_loader_exception_metadata(&mut self, object: ObjectRef, reset: bool) -> Result<()> {
        if self.managed_loading.loader_owners.is_empty() { return Ok(()); }
        let methods = self.frames.iter().map(|frame| (*frame.method).clone()).collect::<Vec<_>>();
        self.managed_loading.exception_metadata.try_reserve(1)
            .map_err(|error| Error::ResourceLimit(error.to_string()))?;
        let entry = self.managed_loading.exception_metadata.entry(object).or_default();
        entry.try_reserve(methods.len()).map_err(|error| Error::ResourceLimit(error.to_string()))?;
        if reset { entry.clear(); }
        for method in methods { if !entry.contains(&method) { entry.push(method); } }
        Ok(())
    }
    pub(in crate::runtime) fn metadata_gc_roots(&mut self, roots: &mut Vec<Value>) -> Result<MetadataRoots> {
        // RAII exception roots are transport ownership, not permanent roots of
        // a failed private initializer. Once cached, preserve the real object
        // identity as a normal conditional exception edge before heap marking.
        let transported = self.type_init.iter().filter_map(|(ty, state)| match state {
            TypeInit::Failed(Trap::Error(error @ Error::ManagedObject(_))) => Some((ty.clone(), error.clone())),
            _ => None,
        }).collect::<Vec<_>>();
        for (ty, error) in transported {
            let trap = self.normalize_trap(error.into());
            self.type_init.insert(ty, TypeInit::Failed(trap));
        }
        let count = self.assemblies.len();
        self.managed_loading.retired.try_reserve(count)
            .map_err(|e| Error::ResourceLimit(e.to_string()))?;
        let mut graph = MetadataRoots::default();
        graph.late_finalizers.extend(self.managed_loading.loader_owners.values().copied());
        for (&assembly, &context) in &self.managed_loading.assembly_contexts {
            if let Some(&owner) = self.managed_loading.loader_owners.get(&context) {
                if self.heap.is_live(owner) { graph.assemblies.insert(assembly, owner); }
            }
        }
        if graph.assemblies.is_empty() {
            roots.extend(self.statics.values().cloned());
            for fields in self.thread_statics.values() { roots.extend(fields.values().cloned()); }
            roots.extend(self.thread_static_defaults.values().cloned());
            roots.extend(self.reflection_types.values().filter(|object| self.heap.is_live(**object)).copied().map(Value::Object));
            for state in self.type_init.values() {
                if let TypeInit::Failed(Trap::Exception(object)) = state { roots.push(Value::Object(*object)); }
            }
            return Ok(graph);
        }
        for (ty, (element, _)) in &self.compound_elements {
            graph.aliases.insert(ty.clone(), vec![element.clone()]);
        }
        self.generic_metadata_aliases(&mut graph.aliases);
        // Before Unload, the native loader lifetime roots its allocation, but
        // not the weak ALC object. This also preserves the CLR-observed cycle
        // where a private static captures its own ALC and prevents automatic
        // unload. Unload releases this root and the owner then holds the ALC.
        for (&context, &owner) in &self.managed_loading.loader_owners {
            if self.heap.is_live(owner) && !self.managed_loading.unloading.contains(&context) {
                roots.push(Value::Object(owner));
            }
        }
        for (&object, methods) in &self.managed_loading.exception_metadata {
            if self.heap.is_live(object) {
                graph.objects.entry(object).or_default().extend(methods.iter().map(|m| Value::MethodPtr(m.clone().into())));
            }
        }
        // Resolved AssemblyRefs are owned by the requesting loader. This
        // preserves dependency islands and permits an unreachable cycle to die.
        for ((context, _), binding) in &self.managed_loading.references {
            let Some(assembly) = binding.assembly_id() else { continue; };
            let value = Value::Token(RuntimeToken::Type(TypeHandle::new(assembly, 0).into()));
            match self.managed_loading.loader_owners.get(context) {
                Some(owner) if self.heap.is_live(*owner) => graph.objects.entry(*owner).or_default().push(value),
                None => roots.push(value),
                _ => (),
            }
        }
        for (field, value) in &self.statics {
            // This legacy synthetic key uses a context ID, not an assembly ID.
            if field.token == CONTEXT_ROOT && field.owner.is_builtin()
                && self.builtin_names.get(&field.owner.token).is_some_and(|name| name == ALC) {
                roots.push(value.clone());
            } else {
                let owners = graph.field_owners(field);
                add_owned(&mut graph, roots, owners,
                    &[Value::Token(RuntimeToken::Field(field.clone().into())), value.clone()]);
            }
        }
        for fields in self.thread_statics.values().chain(std::iter::once(&self.thread_static_defaults)) {
            for (field, value) in fields {
                let owners = graph.field_owners(field);
                add_owned(&mut graph, roots, owners,
                    &[Value::Token(RuntimeToken::Field(field.clone().into())), value.clone()]);
            }
        }
        for (ty, &object) in &self.reflection_types {
            if self.heap.is_live(object) {
                let owners = graph.type_owners(ty);
                add_owned(&mut graph, roots, owners, &[Value::Object(object)]);
            }
        }
        for (ty, state) in &self.type_init {
            let mut values = vec![Value::Token(RuntimeToken::Type(ty.clone().into()))];
            if let TypeInit::Failed(Trap::Exception(object)) = state { values.push(Value::Object(*object)); }
            if matches!(state, TypeInit::Running(_)) { roots.extend(values); }
            else {
                let owners = graph.type_owners(ty);
                add_owned(&mut graph, roots, owners, &values);
            }
        }
        for (ty, _) in self.type_init_waits.values() {
            roots.push(Value::Token(RuntimeToken::Type(ty.clone().into())));
        }
        if let Some(assembly) = self.entry_assembly() {
            roots.push(Value::Token(RuntimeToken::Type(TypeHandle::new(assembly, 0).into())));
        }
        Ok(graph)
    }

    pub(in crate::runtime) fn reclaim_loader_allocations(&mut self, graph: &MetadataRoots) {
        // Object finalizers (including metadata-owning finalizer targets) have
        // participated in the heap's second mark. Only fully dead owners are
        // eligible; a finalizer running or pending can never lose its image.
        let dead_owners: HashSet<_> = self.managed_loading.loader_owners.values().copied()
            .filter(|owner| !self.heap.is_live(*owner)).collect();
        let retired: HashSet<_> = self.managed_loading.assembly_contexts.iter()
            .filter_map(|(&assembly, context)| self.managed_loading.loader_owners.get(context)
                .is_some_and(|owner| dead_owners.contains(owner)).then_some(assembly)).collect();
        // Weak descriptor entries are pruned even when no image dies.
        let domain = self.domain.as_mut().expect("active managed domain");
        domain.reflection_types.retain(|_, object| domain.heap.is_live(*object));
        domain.managed_loading.exception_metadata.retain(|object, _| domain.heap.is_live(*object));
        if retired.is_empty() {
            domain.managed_loading.references.retain(|(context, _), _|
                !domain.managed_loading.loader_owners.get(context).is_some_and(|owner| dead_owners.contains(owner)));
            domain.managed_loading.shared_profiles.retain(|(context, _)|
                !domain.managed_loading.loader_owners.get(context).is_some_and(|owner| dead_owners.contains(owner)));
            domain.managed_loading.loader_owners.retain(|_, owner| !dead_owners.contains(owner));
            return;
        }
        let dead_type = |ty: &TypeHandle| graph.type_owners(ty).iter().any(|owner| dead_owners.contains(owner));
        let dead_field = |field: &FieldHandle| graph.field_owners(field).iter().any(|owner| dead_owners.contains(owner));
        domain.statics.retain(|field, _| {
            if field.token == CONTEXT_ROOT && field.owner.is_builtin()
                && domain.builtin_names.get(&field.owner.token).is_some_and(|name| name == ALC) { true }
            else { !dead_field(field) }
        });
        for fields in domain.thread_statics.values_mut() { fields.retain(|field, _| !dead_field(field)); }
        domain.thread_static_defaults.retain(|field, _| !dead_field(field));
        domain.type_init.retain(|ty, _| !dead_type(ty));
        // Nested reference-free value field types can come from another context.
        // Rebuild these bounded templates after any context is reclaimed.
        domain.direct_zero_templates.clear();
        domain.empty_dictionary_templates.clear();
        domain.reflection_types.retain(|ty, _| !dead_type(ty));
        domain.memory_view_layouts.retain(|ty, _| !dead_type(ty));
        domain.native_fields.retain(|field, (_, _, ty)| !dead_type(&field.owner) && !dead_type(ty));
        domain.cil_layouts.retain(|ty, _| !dead_type(ty));
        domain.span_covariant_elements.retain(|(a, b)| !dead_type(a) && !dead_type(b));
        #[cfg(all(any(target_arch = "aarch64", target_arch = "x86_64"), any(target_os = "macos", target_os = "windows", target_os = "linux", target_os = "android")))]
        if let Some(cache) = &mut domain.leaf_jit { cache.retire(&retired); }
        domain.bodies.retain(|(assembly, _), _| !retired.contains(assembly));
        let synthetic: Vec<_> = graph.aliases.keys().filter(|ty| dead_type(ty)).cloned().collect();
        for ty in &synthetic { domain.builtin_names.remove(&ty.token); }
        domain.array_types.retain(|ty, (element, _)| !dead_type(ty) && !dead_type(element));
        domain.compound_types.retain(|(element, _), ty| !dead_type(element) && !dead_type(ty));
        domain.compound_elements.retain(|ty, (element, _)| !dead_type(ty) && !dead_type(element));
        domain.app_context_host.locations.retain(|assembly, _| !retired.contains(assembly));
        domain.assembly_identities.retain(|_, assembly| !retired.contains(assembly));
        domain.managed_loading.references.retain(|(context, _), binding| {
            !domain.managed_loading.loader_owners.get(context).is_some_and(|owner| dead_owners.contains(owner))
                && !binding.assembly_id().is_some_and(|assembly| retired.contains(&assembly))
        });
        domain.managed_loading.shared_profiles.retain(|(context, _)|
            !domain.managed_loading.loader_owners.get(context).is_some_and(|owner| dead_owners.contains(owner)));
        for cache in &mut domain.managed_loading.caches { cache.retain(|_, assembly| !retired.contains(assembly)); }
        domain.managed_loading.file_contexts.retain(|_, assembly| !retired.contains(assembly));
        domain.managed_loading.assembly_contexts.retain(|assembly, _| !retired.contains(assembly));
        domain.managed_loading.loader_owners.retain(|_, owner| !dead_owners.contains(owner));
        let placeholder = domain.managed_loading.tombstone.as_ref().expect("prepared loader tombstone").clone();
        for &assembly in &retired {
            domain.assemblies[assembly] = placeholder.clone();
            domain.managed_loading.retired.insert(assembly);
        }
        self.release_metadata_admission(&retired);
        self.release_assembly_resources(&retired);
        self.release_assembly_symbols(&retired);
        self.release_generic_metadata(graph, &dead_owners);
    }
}
